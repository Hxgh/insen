//! CFPlugIn and AudioServerPlugIn.h ABI. Core Audio owns the host, and the one
//! process-wide driver and its immutable dispatch table live as long as the image.
use crate::{DEVICE, io, properties};
use objc2_core_audio::{
    AudioObjectPropertyAddress as Address, AudioServerPlugInClientInfo as Client,
    kAudioHardwareBadDeviceError, kAudioHardwareIllegalOperationError,
    kAudioHardwareUnsupportedOperationError,
};
use objc2_core_foundation::{CFPlugIn, CFUUID, CFUUIDBytes};
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicPtr, AtomicU32, Ordering::*},
};

type Ptr = *mut c_void;
type ConstPtr = *const c_void;
type Configure = extern "C" fn(Ptr, u32, u64, Ptr) -> i32;
type ClientChange = extern "C" fn(Ptr, u32, *const Client) -> i32;
type Boundary = extern "C" fn(Ptr, u32, u32, u32, u32, *const io::Cycle) -> i32;

// objc2-core-audio does not expose AudioServerPlugInDriverInterface.
// The test host is compiled against Apple's header to check this layout.
#[repr(C)]
struct Interface {
    reserved: usize,
    query: unsafe extern "C" fn(Ptr, CFUUIDBytes, *mut Ptr) -> i32,
    retain: extern "C" fn(Ptr) -> u32,
    release: extern "C" fn(Ptr) -> u32,
    initialize: extern "C" fn(Ptr, *const Host) -> i32,
    create_device: extern "C" fn(Ptr, ConstPtr, *const Client, *mut u32) -> i32,
    destroy_device: extern "C" fn(Ptr, u32) -> i32,
    add_client: ClientChange,
    remove_client: ClientChange,
    perform_configuration: Configure,
    abort_configuration: Configure,
    has: unsafe extern "C" fn(Ptr, u32, i32, *const Address) -> u8,
    settable: unsafe extern "C" fn(Ptr, u32, i32, *const Address, *mut u8) -> i32,
    size: unsafe extern "C" fn(Ptr, u32, i32, *const Address, u32, ConstPtr, *mut u32) -> i32,
    get: unsafe extern "C" fn(
        Ptr,
        u32,
        i32,
        *const Address,
        u32,
        ConstPtr,
        u32,
        *mut u32,
        Ptr,
    ) -> i32,
    set: unsafe extern "C" fn(Ptr, u32, i32, *const Address, u32, ConstPtr, u32, ConstPtr) -> i32,
    start: extern "C" fn(Ptr, u32, u32) -> i32,
    stop: extern "C" fn(Ptr, u32, u32) -> i32,
    timestamp: unsafe extern "C" fn(Ptr, u32, u32, *mut f64, *mut u64, *mut u64) -> i32,
    will_do: unsafe extern "C" fn(Ptr, u32, u32, u32, *mut u8, *mut u8) -> i32,
    begin: Boundary,
    process: unsafe extern "C" fn(Ptr, u32, u32, u32, u32, u32, *const io::Cycle, Ptr, Ptr) -> i32,
    end: Boundary,
}

#[repr(C)]
struct Host {
    // Only the first member of AudioServerPlugInHostInterface is needed.
    properties_changed: Option<unsafe extern "C" fn(*const Host, u32, u32, *const Address) -> i32>,
}

static DRIVER: &Interface = &Interface {
    reserved: 0,
    query,
    retain,
    release,
    initialize,
    create_device,
    destroy_device,
    add_client: client_change,
    remove_client: client_change,
    perform_configuration: configure,
    abort_configuration: configure,
    has: properties::has,
    settable: properties::settable,
    size: properties::size,
    get: properties::get,
    set: properties::set,
    start: io::start,
    stop: io::stop,
    timestamp: io::timestamp,
    will_do: io::will_do,
    begin: io::boundary,
    process: io::process,
    end: io::boundary,
};
static HOST: AtomicPtr<Host> = AtomicPtr::new(ptr::null_mut());
static REFERENCES: AtomicU32 = AtomicU32::new(0);
const PLUGIN_TYPE: [u8; 16] = 0x443ABAB8_E7B3_491A_B985_BEB9187030DB_u128.to_be_bytes();
const FACTORY: [u8; 16] = 0x8845A4FE_599A_4EE7_BA39_C7704F308FB3_u128.to_be_bytes();
const DRIVER_INTERFACE: [u8; 16] = 0xEEA5773D_CC43_49F1_8E00_8F96E7D23B17_u128.to_be_bytes();
const I_UNKNOWN: [u8; 16] = 0x00000000_0000_0000_C000_000000000046_u128.to_be_bytes();

fn instance() -> Ptr {
    ptr::from_ref(&DRIVER).cast_mut().cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn Insen_Create(_: ConstPtr, kind: *const CFUUID) -> Ptr {
    if unsafe { kind.as_ref() }.is_some_and(|id| id.uuid_bytes() == PLUGIN_TYPE.into()) {
        retain(instance());
        instance()
    } else {
        ptr::null_mut()
    }
}

unsafe extern "C" fn query(driver: Ptr, id: CFUUIDBytes, out: *mut Ptr) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return 0x80000005_u32 as i32;
    };
    *out = ptr::null_mut();
    if driver != instance() || !matches!(<[u8; 16]>::from(id), DRIVER_INTERFACE | I_UNKNOWN) {
        return 0x80000004_u32 as i32;
    }
    *out = driver;
    retain(driver);
    0
}

extern "C" fn retain(_: Ptr) -> u32 {
    let count = REFERENCES.fetch_add(1, Relaxed).wrapping_add(1);
    if count == 1 {
        CFPlugIn::add_instance_for_factory(
            CFUUID::from_uuid_bytes(None, FACTORY.into()).as_deref(),
        );
    }
    count
}

extern "C" fn release(_: Ptr) -> u32 {
    let Ok(count) = REFERENCES.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)) else {
        return 0;
    };
    if count == 1 {
        CFPlugIn::remove_instance_for_factory(
            CFUUID::from_uuid_bytes(None, FACTORY.into()).as_deref(),
        );
    }
    count - 1
}

extern "C" fn initialize(driver: Ptr, host: *const Host) -> i32 {
    if driver != instance() || host.is_null() {
        return kAudioHardwareIllegalOperationError;
    }
    HOST.store(host.cast_mut(), Release);
    io::initialize()
}

pub(crate) fn notify(object: u32, property: &Address) {
    // Initialize supplies this pointer for the entire lifetime of the plug-in.
    if let Some(host) = unsafe { HOST.load(Acquire).as_ref() }
        && let Some(callback) = host.properties_changed
    {
        unsafe { callback(host, object, 1, property) };
    }
}

extern "C" fn create_device(_: Ptr, _: ConstPtr, _: *const Client, _: *mut u32) -> i32 {
    kAudioHardwareUnsupportedOperationError
}

extern "C" fn destroy_device(_: Ptr, _: u32) -> i32 {
    kAudioHardwareUnsupportedOperationError
}

extern "C" fn client_change(_: Ptr, id: u32, _: *const Client) -> i32 {
    if id == DEVICE {
        0
    } else {
        kAudioHardwareBadDeviceError
    }
}

extern "C" fn configure(_: Ptr, id: u32, _: u64, _: Ptr) -> i32 {
    if id == DEVICE {
        0
    } else {
        kAudioHardwareBadDeviceError
    }
}
