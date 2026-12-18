//! A private serial queue for report 1 on the selected Xiaomi keyboard.
//! No event tap, keyboard seizure, or report callback on the manager.
use super::{Button, Identity, PRODUCT, VENDOR, select};
use block2::{Block, RcBlock};
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSNumber, NSSet, NSString, ns_string};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::*},
    },
};

type Device = AnyObject;
type Report = unsafe extern "C" fn(*mut c_void, i32, *mut c_void, u32, u32, *mut u8, isize);
type Removal = unsafe extern "C" fn(*mut c_void, i32, *mut c_void);
type Criteria = NSDictionary<NSString, NSNumber>;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(allocator: *const c_void, options: u32) -> *mut AnyObject;
    fn IOHIDManagerSetDeviceMatching(manager: &AnyObject, matching: &Criteria);
    fn IOHIDManagerCopyDevices(manager: &AnyObject) -> *mut NSSet;
    fn IOHIDDeviceGetProperty(device: &Device, key: &NSString) -> *const AnyObject;
    fn IOHIDDeviceConformsTo(device: &Device, page: u32, usage: u32) -> u8;
    fn IOHIDDeviceOpen(device: &Device, options: u32) -> i32;
    fn IOHIDDeviceClose(device: &Device, options: u32) -> i32;
    fn IOHIDDeviceSetDispatchQueue(device: &Device, queue: &DispatchQueue);
    fn IOHIDDeviceSetCancelHandler(device: &Device, callback: &Block<dyn Fn()>);
    fn IOHIDDeviceRegisterInputReportCallback(
        device: &Device,
        data: *mut u8,
        size: isize,
        callback: Report,
        context: *mut c_void,
    );
    fn IOHIDDeviceRegisterRemovalCallback(device: &Device, callback: Removal, context: *mut c_void);
    fn IOHIDDeviceActivate(device: &Device);
    fn IOHIDDeviceCancel(device: &Device);
}

fn property(device: &Device, key: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: the returned property is borrowed from a retained IOHIDDeviceRef.
    unsafe { Retained::retain(IOHIDDeviceGetProperty(device, key).cast_mut()) }
}

fn find(device_id: &str, keyboard: &Identity) -> Option<Retained<Device>> {
    let filter = Criteria::from_retained_objects(
        &[ns_string!("VendorID"), ns_string!("ProductID")],
        &[NSNumber::new_u64(VENDOR), NSNumber::new_u64(PRODUCT)],
    );
    // SAFETY: kIOHIDManagerOptionIndependentDevices lets a retained device
    // outlive its manager. Only the selected keyboard will ever be opened.
    let devices = unsafe {
        let manager = Retained::from_raw(IOHIDManagerCreate(ptr::null(), 8))?;
        IOHIDManagerSetDeviceMatching(&manager, &filter);
        Retained::from_raw(IOHIDManagerCopyDevices(&manager))?
    };
    let candidates: Vec<_> = devices
        .iter()
        .filter_map(|device| {
            if unsafe { IOHIDDeviceConformsTo(&device, 1, 6) } == 0 {
                return None;
            }
            let identity = Identity::parse(|key| property(&device, key))?;
            Some((device, identity))
        })
        .collect();
    let index = select(candidates.iter().map(|(_, i)| i), device_id)?;
    let (device, identity) = &candidates[index];
    if let (Some(a), Some(b)) = (keyboard.location, identity.location)
        && a != b
    {
        return None;
    }
    Some(device.clone())
}

const STARTING: u8 = 0;
const ACTIVE: u8 = 1;
const STOPPED: u8 = 2;

pub(super) struct Listener {
    device: Retained<Device>,
    status: Arc<AtomicU8>,
}

impl Listener {
    pub(super) fn open(
        device_id: &str,
        keyboard: &Identity,
        bound: Vec<Button>,
        notify: impl Fn(Option<Vec<Button>>) + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
        let device = find(device_id, keyboard).ok_or("device")?;
        let count = property(&device, ns_string!("MaxInputReportSize"))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map_or(64, |n| n.as_u64())
            .max(8);
        if count > 4096 {
            return Err("device");
        }
        let queue = DispatchQueue::new("io.insen.remote", DispatchQueueAttr::SERIAL);
        let status = Arc::new(AtomicU8::new(STARTING));
        let session = Box::new(Session {
            bound,
            down: RefCell::new(Vec::new()),
            notify: Box::new(notify),
            status: status.clone(),
            capacity: count as usize,
        });
        let context = ptr::from_ref(session.as_ref()).cast_mut().cast();
        let mut buffer = vec![0u8; count as usize].into_boxed_slice();
        let bytes = buffer.as_mut_ptr();
        // IOKit holds the block until all queued callbacks are finished.
        // Keep the device, callback data and report storage alive until then.
        let owner = RefCell::new(Some((device.clone(), session, buffer)));
        let release = RcBlock::new(move || drop(owner.take()));
        // SAFETY: all callbacks are registered before activation, and execute
        // serially. Opening with zero options preserves unbound native keys.
        unsafe {
            if IOHIDDeviceOpen(&device, 0) != 0 {
                return Err(if super::input_allowed() {
                    "device"
                } else {
                    "input"
                });
            }
            IOHIDDeviceSetDispatchQueue(&device, &queue);
            IOHIDDeviceSetCancelHandler(&device, &release);
            IOHIDDeviceRegisterInputReportCallback(&device, bytes, count as isize, report, context);
            IOHIDDeviceRegisterRemovalCallback(&device, removed, context);
            IOHIDDeviceActivate(&device);
        }
        Ok(Self { device, status })
    }

    pub(super) fn arm(&self) -> bool {
        self.status
            .compare_exchange(STARTING, ACTIVE, AcqRel, Acquire)
            .is_ok()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.status.store(STOPPED, Release);
        // SAFETY: only open, activated devices can produce a Listener. The
        // cancel handler holds another reference while callbacks drain.
        unsafe {
            IOHIDDeviceClose(&self.device, 0);
            IOHIDDeviceCancel(&self.device);
        }
    }
}

struct Session {
    bound: Vec<Button>,
    down: RefCell<Vec<Button>>,
    notify: Box<dyn Fn(Option<Vec<Button>>) + Send + Sync>,
    status: Arc<AtomicU8>,
    capacity: usize,
}

impl Session {
    fn send(&self, snapshot: Option<Vec<Button>>) {
        // A caller's callback must not unwind through the IOKit ABI.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.notify)(snapshot);
        }));
    }

    fn update(&self, id: u32, bytes: &[u8]) {
        if self.status.load(Acquire) != ACTIVE || id != 1 {
            return;
        }
        // A report is a snapshot of little-endian keyboard usages. Some
        // firmware prefixes the six-byte payload with its report number.
        let payload = match bytes {
            [1, data @ ..] if data.len() == 6 => data,
            data if !data.is_empty() && data.len().is_multiple_of(2) => data,
            _ => return,
        };
        let mut next: Vec<_> = payload
            .chunks_exact(2)
            .filter_map(|pair| Button::from_usage(u16::from_le_bytes([pair[0], pair[1]])))
            .filter(|b| self.bound.contains(b))
            .collect();
        next.sort_unstable();
        next.dedup();
        if *self.down.borrow() != next {
            self.down.replace(next.clone());
            self.send(Some(next));
        }
    }

    fn disconnect(&self) {
        if self.status.swap(STOPPED, AcqRel) == ACTIVE {
            self.send(None);
        }
    }
}

unsafe extern "C" fn report(
    context: *mut c_void,
    result: i32,
    _: *mut c_void,
    kind: u32,
    id: u32,
    data: *mut u8,
    len: isize,
) {
    // SAFETY: only registered with a live Session on the device's serial
    // queue. The report belongs to IOKit for the duration of this callback.
    let s = unsafe { &*context.cast::<Session>() };
    if result != 0 {
        s.disconnect();
    } else if kind == 0 && !data.is_null() && len > 0 && len as usize <= s.capacity {
        s.update(id, unsafe {
            std::slice::from_raw_parts(data, len as usize)
        });
    }
}

unsafe extern "C" fn removed(context: *mut c_void, _: i32, _: *mut c_void) {
    // SAFETY: same serial queue and lifetime as report().
    unsafe { &*context.cast::<Session>() }.disconnect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    #[ignore = "requires a paired Xiaomi remote; reads identities only"]
    fn match_paired_remote() {
        let config = crate::config::Config::load(&crate::config::default_dir()).unwrap();
        let id = config.preferred_device_id.expect("no saved remote");
        let services = super::super::Services::open().expect("missing HID services");
        let identities = services.keyboards.iter().map(|k| &k.identity);
        let idx = select(identities, &id).expect("no unique service for the paired device");
        let keyboard = &services.keyboards[idx];
        assert!(keyboard.read().is_some(), "unrecognized mapping format");
        assert!(
            find(&id, &keyboard.identity).is_some(),
            "no matching raw HID device"
        );
    }

    #[test]
    fn home_report_previews_and_triggers_the_desktop_chord_once() {
        use crate::{bindings::Presses, config::Config};
        use std::time::{Duration, Instant};

        let (tx, rx) = mpsc::channel();
        let session = Session {
            bound: Button::ALL.to_vec(),
            down: RefCell::new(Vec::new()),
            notify: Box::new(move |keys| tx.send(keys).unwrap()),
            status: Arc::new(AtomicU8::new(ACTIVE)),
            capacity: 64,
        };
        session.update(1, &[1, 0x4a, 0, 0, 0, 0, 0]);
        session.update(1, &[0x4a, 0, 0, 0, 0, 0]);
        let report = rx.try_recv().unwrap().unwrap();
        assert_eq!(report, [Button::Home]);
        assert!(rx.try_recv().is_err());

        let mut presses = Presses::default();
        let bindings = Config::default().bindings;
        let start = Instant::now();
        presses.change(&report, start);
        let (keys, delay) = presses.current(&bindings, start);
        assert_eq!(keys, [63, 103]);
        assert_eq!(delay, Some(Duration::from_millis(45)));
        assert!(
            presses
                .current(&bindings, start + delay.unwrap())
                .0
                .is_empty()
        );
        session.update(1, &[0; 6]);
        assert_eq!(rx.try_recv().unwrap(), Some(vec![]));
    }

    #[test]
    fn report_snapshots_filter_unbound_keys_and_send_only_edges() {
        let (tx, rx) = mpsc::channel();
        let s = Session {
            bound: vec![Button::Voice, Button::Back],
            down: RefCell::new(Vec::new()),
            notify: Box::new(move |keys| tx.send(keys).unwrap()),
            status: Arc::new(AtomicU8::new(STARTING)),
            capacity: 64,
        };
        s.update(1, &[0xf1, 0]);
        s.status.store(ACTIVE, Release);
        s.update(1, &[0x52, 0]);
        s.update(1, &[1, 0x3e, 0, 0, 0, 0, 0]);
        s.update(1, &[0x0c, 0, 0x3e, 0, 0, 0]);
        s.update(2, &[0, 0]);
        s.update(1, &[2, 0, 0, 0, 0, 0, 0]);
        s.update(1, &[0xf1, 0, 0x0c, 0]);
        s.update(1, &[0x3e, 1, 0xf1, 0]);
        s.update(1, &[0; 6]);
        s.update(1, &[0; 6]);
        s.update(1, &[0x3e, 0]);
        s.disconnect();
        s.disconnect();
        s.update(1, &[0; 6]);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [
                Some(vec![Button::Voice]),
                Some(vec![Button::Voice, Button::Back]),
                Some(vec![Button::Back]),
                Some(vec![]),
                Some(vec![Button::Voice]),
                None,
            ]
        );
    }
}
