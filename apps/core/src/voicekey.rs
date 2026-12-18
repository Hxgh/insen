//! Device-scoped keyboard mapping. Unbound buttons remain native.
mod reports;

use crate::bindings::Button;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, ns_string};
use reports::Listener;
use std::ffi::c_void;

const VENDOR: u64 = 0x2717;
const PRODUCT: u64 = 0x32b8;
type Rules = Vec<(u64, u64)>;

#[derive(Default)]
pub struct Mapping {
    // Registry IDs identify one service lifetime. Never undo on a re-paired device.
    owned: Option<(u64, Rules)>,
    listener: Option<Listener>,
}

impl Mapping {
    /// The owner calls this on its control thread. Only complete button snapshots
    /// cross the HID queue. None denotes device removal, not an ordinary key-up.
    pub fn apply(
        &mut self,
        device_id: &str,
        buttons: &[Button],
        native: &Rules,
        on_change: impl Fn(Option<Vec<Button>>) + Send + Sync + 'static,
    ) -> Result<(), &'static str> {
        self.restore();
        if self.owned.is_some() {
            return Err("conflict");
        }
        let monitor = input_allowed();
        let required = buttons.iter().any(|&button| button != Button::Voice);
        if required && !monitor {
            return Err("input");
        }
        let observe_only = buttons.is_empty() && native.is_empty();
        if observe_only && !monitor {
            return Ok(());
        }
        let services = Services::open().ok_or("device")?;
        let names = services.keyboards.iter().map(|k| &k.identity);
        let keyboard = select(names, device_id)
            .map(|i| &services.keyboards[i])
            .ok_or("device")?;
        // Open the raw device before muting any native action. The callback stays
        // disarmed until the keyboard's mapping has been read back successfully.
        let listener = if monitor {
            let result = Listener::open(
                device_id,
                &keyboard.identity,
                Button::ALL.to_vec(),
                on_change,
            );
            if !required && !observe_only {
                result.ok()
            } else {
                Some(result?)
            }
        } else {
            None
        };
        // With no mappings, feedback needs no access to UserKeyMapping.
        if observe_only {
            self.listener = listener;
            return self
                .listener
                .as_ref()
                .is_some_and(Listener::arm)
                .then_some(())
                .ok_or("device");
        }
        // Opening a device can take time. Read the latest rules immediately
        // before writing, so changes by another remapper are preserved.
        let mut current = keyboard.read().ok_or("conflict")?;
        let added = combined_rules(&current, buttons, native)?;
        if !added.is_empty() {
            current.extend_from_slice(&added);
            self.owned = Some((keyboard.id, added));
            if !keyboard.write(&current) {
                self.restore();
                return Err(if !input_allowed() {
                    "input"
                } else {
                    "conflict"
                });
            }
        }
        if let Some(listener) = &listener
            && !listener.arm()
        {
            self.restore();
            return Err("device");
        }
        self.listener = listener;
        Ok(())
    }

    pub fn restore(&mut self) {
        self.listener = None;
        let Some((id, owned)) = &self.owned else {
            return;
        };
        let Some(services) = Services::open() else {
            return;
        };
        if let Some(keyboard) = services.keyboards.iter().find(|k| k.id == *id) {
            let Some(mut rules) = keyboard.read() else {
                return;
            };
            if revert(&mut rules, owned) && !keyboard.write(&rules) {
                return;
            }
        }
        self.owned = None;
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        self.restore();
    }
}

const F5: u64 = (7 << 32) | 0x3e;
const GLOBE: u64 = (0xff << 32) | 3;

// RemoteMic maps only the RC001/RC003 F5 usage for held Fn.
pub fn native_rule(button: Button, binding: &crate::bindings::Binding) -> Option<(u64, u64)> {
    if binding.mode != crate::bindings::Mode::Hold {
        return None;
    }
    let usage = match (button, binding.keys.as_slice()) {
        (Button::Voice, [63]) => return Some((F5, GLOBE)),
        (Button::Power, [53]) => 0x29,
        (Button::Back, [51]) => 0x2a,
        (Button::Menu, [110]) => 0x65,
        _ => return None,
    };
    Some(((7 << 32) | u64::from(button.usages()[0]), (7 << 32) | usage))
}

fn combined_rules(
    existing: &Rules,
    buttons: &[Button],
    native: &Rules,
) -> Result<Rules, &'static str> {
    let mut rules = additions(existing, buttons)?;
    for &(source, dest) in native {
        if source == dest {
            continue;
        }
        match existing.iter().chain(&rules).find(|rule| rule.0 == source) {
            Some(rule) if rule.1 != dest => return Err("conflict"),
            Some(_) => {}
            None => rules.push((source, dest)),
        }
    }
    Ok(rules)
}

/// Do not clobber an existing remapper's bindings, even on our selected remote.
/// Identical existing rules stay in the user's ownership across disconnects.
fn additions(existing: &Rules, buttons: &[Button]) -> Result<Rules, &'static str> {
    let mut added = Vec::new();
    for &button in buttons {
        let destination = 0;
        for &usage in button.usages() {
            let source = (7 << 32) | u64::from(usage);
            match existing.iter().chain(&added).find(|rule| rule.0 == source) {
                Some(rule) if rule.1 != destination => return Err("conflict"),
                Some(_) => {}
                None => added.push((source, destination)),
            }
        }
    }
    Ok(added)
}

fn revert(current: &mut Rules, owned: &Rules) -> bool {
    let before = current.len();
    current.retain(|rule| !owned.contains(rule));
    current.len() != before
}

struct Keyboard {
    service: Retained<AnyObject>,
    id: u64,
    identity: Identity,
}

struct Identity {
    physical: Option<String>,
    location: Option<u32>,
    known_name: bool,
}

impl Identity {
    fn parse(get: impl Fn(&NSString) -> Option<Retained<AnyObject>>) -> Option<Self> {
        let number = |key| get(key)?.downcast::<NSNumber>().ok().map(|n| n.as_u64());
        let string = |key| get(key)?.downcast::<NSString>().ok().map(|s| s.to_string());
        if number(ns_string!("VendorID")) != Some(VENDOR)
            || number(ns_string!("ProductID")) != Some(PRODUCT)
            || !matches!(
                string(ns_string!("Transport")).as_deref(),
                Some("Bluetooth" | "BluetoothLowEnergy" | "Bluetooth Low Energy")
            )
        {
            return None;
        }
        let product = string(ns_string!("Product")).unwrap_or_default();
        if product.starts_with("V-") {
            return None;
        }
        let physical = match get(ns_string!("PhysicalDeviceUniqueID")) {
            Some(value) => Some(value.downcast_ref::<NSString>()?.to_string()),
            None => None,
        };
        Some(Self {
            physical,
            // IOHIDService may sign-extend the device's 32-bit LocationID.
            location: number(ns_string!("LocationID"))
                .map(|id| id as u32)
                .filter(|&id| id != 0),
            known_name: crate::admission::known_name(&product),
        })
    }
}

fn select<'a>(
    identities: impl ExactSizeIterator<Item = &'a Identity>,
    device_id: &str,
) -> Option<usize> {
    if device_id.is_empty() {
        return None;
    }
    let only = identities.len() == 1;
    let mut matches = identities.enumerate().filter_map(|(index, identity)| {
        let matched = identity
            .physical
            .as_deref()
            .map_or(only && identity.known_name, |id| {
                id.eq_ignore_ascii_case(device_id)
            });
        matched.then_some(index)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub fn input_allowed() -> bool {
    // kIOHIDRequestTypeListenEvent = 1, kIOHIDAccessTypeGranted = 0.
    unsafe { IOHIDCheckAccess(1) == 0 }
}

pub fn request_input() -> bool {
    unsafe { IOHIDRequestAccess(1) }
}

// Public IOKit/hidsystem/{IOHIDEventSystemClient,IOHIDServiceClient}.h.
// Both client types bridge to id. Create/Copy return owned objects, Get borrows.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(kind: u32) -> u32;
    fn IOHIDRequestAccess(kind: u32) -> bool;
    fn IOHIDEventSystemClientCreateSimpleClient(allocator: *const c_void) -> *mut AnyObject;
    fn IOHIDEventSystemClientCopyServices(client: &AnyObject) -> *mut NSArray;
    fn IOHIDServiceClientConformsTo(service: &AnyObject, page: u32, usage: u32) -> i32;
    fn IOHIDServiceClientGetRegistryID(service: &AnyObject) -> *const AnyObject;
    fn IOHIDServiceClientCopyProperty(service: &AnyObject, key: &NSString) -> *mut AnyObject;
    fn IOHIDServiceClientSetProperty(service: &AnyObject, key: &NSString, value: &AnyObject) -> u8;
}

struct Services {
    keyboards: Vec<Keyboard>,
    _client: Retained<AnyObject>,
}

fn property(service: &AnyObject, key: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: service belongs to the live event system client.
    unsafe { Retained::from_raw(IOHIDServiceClientCopyProperty(service, key)) }
}

impl Services {
    fn open() -> Option<Self> {
        // SAFETY: null selects the default allocator. Keep the client alive for all
        // accesses to objects in its copied list of IOHIDServiceClientRefs.
        let client = unsafe {
            Retained::from_raw(IOHIDEventSystemClientCreateSimpleClient(std::ptr::null()))?
        };
        let services = unsafe { Retained::from_raw(IOHIDEventSystemClientCopyServices(&client))? };
        let mut keyboards = Vec::new();
        for service in services.iter() {
            if unsafe { IOHIDServiceClientConformsTo(&service, 1, 6) } == 0 {
                continue;
            }
            let Some(identity) = Identity::parse(|key| property(&service, key)) else {
                continue;
            };
            let id = unsafe { IOHIDServiceClientGetRegistryID(&service).as_ref()? }
                .downcast_ref::<NSNumber>()?
                .as_u64();
            keyboards.push(Keyboard {
                service,
                id,
                identity,
            });
        }
        Some(Self {
            keyboards,
            _client: client,
        })
    }
}

fn keys() -> [&'static NSString; 2] {
    [
        ns_string!("HIDKeyboardModifierMappingSrc"),
        ns_string!("HIDKeyboardModifierMappingDst"),
    ]
}

impl Keyboard {
    fn read(&self) -> Option<Rules> {
        let Some(table) = property(&self.service, ns_string!("UserKeyMapping")) else {
            return Some(Vec::new());
        };
        parse_rules(&table)
    }

    fn write(&self, rules: &Rules) -> bool {
        let array = make_table(rules);
        // SAFETY: NSArray/NSDictionary/NSNumber bridge to their CF equivalents.
        let accepted = unsafe {
            IOHIDServiceClientSetProperty(&self.service, ns_string!("UserKeyMapping"), &array)
        };
        accepted != 0 && self.read().as_ref() == Some(rules)
    }
}

fn parse_rules(table: &AnyObject) -> Option<Rules> {
    let mut rules = Vec::new();
    for value in table.downcast_ref::<NSArray>()?.iter() {
        let dict = value.downcast_ref::<NSDictionary>()?;
        let get =
            |key: &NSString| Some(dict.objectForKey(key)?.downcast_ref::<NSNumber>()?.as_u64());
        let [src, dst] = keys();
        let source = get(src)?;
        // Never rewrite a table whose contents we cannot round-trip.
        if dict.count() != 2 || rules.iter().any(|&(src, _)| src == source) {
            return None;
        }
        rules.push((source, get(dst)?));
    }
    Some(rules)
}

fn make_table(rules: &Rules) -> Retained<NSArray<NSDictionary<NSString, NSNumber>>> {
    let entries: Vec<_> = rules
        .iter()
        .map(|&(src, dst)| {
            NSDictionary::<NSString, NSNumber>::from_retained_objects(
                &keys(),
                &[NSNumber::new_u64(src), NSNumber::new_u64(dst)],
            )
        })
        .collect();
    NSArray::from_retained_slice(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const I: u64 = (7 << 32) | 0x0c;
    const UP: u64 = (7 << 32) | 0x52;

    #[test]
    fn property_roundtrip_and_malformed_mappings() {
        let rules = vec![(F5, GLOBE), (0x7_0000_00e3, 0x7_0000_00e1)];
        assert_eq!(parse_rules(&make_table(&rules)), Some(rules));
        assert_eq!(parse_rules(&make_table(&vec![])), Some(vec![]));
        assert!(parse_rules(&make_table(&vec![(UP, 0), (UP, GLOBE)])).is_none());
        assert!(parse_rules(ns_string!("invalid")).is_none());
    }

    fn identity(id: Option<&str>, known_name: bool) -> Identity {
        Identity {
            physical: id.map(str::to_owned),
            location: None,
            known_name,
        }
    }

    #[test]
    fn ble_location_matches_signed_service_and_unsigned_device() {
        let parsed = |location: u64| {
            let values = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    ns_string!("VendorID"),
                    ns_string!("ProductID"),
                    ns_string!("Transport"),
                    ns_string!("LocationID"),
                ],
                &[
                    &NSNumber::new_u64(VENDOR),
                    &NSNumber::new_u64(PRODUCT),
                    ns_string!("Bluetooth Low Energy"),
                    &NSNumber::new_u64(location),
                ],
            );
            Identity::parse(|key| values.objectForKey(key)).unwrap()
        };
        assert_eq!(
            parsed(0xffff_ffff_8765_4321).location,
            parsed(0x8765_4321).location
        );
    }

    #[test]
    fn require_exact_physical_id_or_a_single_recognized_remote() {
        let names = [
            identity(Some("AB"), true),
            identity(Some("BA"), false),
            identity(None, true),
        ];
        assert_eq!(select(names.iter(), "ba"), Some(1));
        assert_eq!(select(names.iter(), "CD"), None);
        assert_eq!(select(names[0..1].iter(), "wrong"), None);
        assert_eq!(select(names[2..].iter(), "AB"), Some(0));
        assert_eq!(select(names[2..].iter(), ""), None);
        assert_eq!(select([identity(None, false)].iter(), "ab"), None);
        assert_eq!(select([&names[0], &names[0]].into_iter(), "AB"), None);
    }

    #[test]
    fn native_fn_only_maps_f5() {
        let voice =
            &vec![native_rule(Button::Voice, &crate::bindings::Binding::native_fn()).unwrap()];
        assert_eq!(
            combined_rules(&vec![(I, 0)], &[], voice),
            Ok(vec![(F5, GLOBE)])
        );
        assert_eq!(combined_rules(&vec![(F5, GLOBE)], &[], voice), Ok(vec![]));
        assert_eq!(combined_rules(&vec![(F5, 0)], &[], voice), Err("conflict"));
        assert_eq!(
            combined_rules(&vec![], &[Button::Up], voice),
            Ok(vec![(UP, 0), (F5, GLOBE)])
        );
    }

    #[test]
    fn only_bound_usages_are_neutralized() {
        let mut rules = additions(&vec![], &[Button::Voice, Button::Up, Button::Up]).unwrap();
        rules.sort();
        assert_eq!(rules, [(I, 0), (F5, 0), (UP, 0)]);
        let mut voice = additions(&vec![], &[Button::Voice]).unwrap();
        voice.sort();
        assert_eq!(voice, [(I, 0), (F5, 0)]);
        assert_eq!(additions(&vec![], &[Button::Up]).unwrap(), [(UP, 0)]);
    }

    #[test]
    fn conflicting_or_overridden_rules_remain_untouched() {
        let existing = vec![(UP, 0), (F5, 123)];
        assert_eq!(additions(&existing, &[Button::Voice]), Err("conflict"));
        assert!(additions(&existing, &[Button::Up]).unwrap().is_empty());
        let mut changed = vec![(F5, 123), (I, GLOBE), (UP, 0)];
        assert!(revert(&mut changed, &vec![(I, GLOBE), (F5, GLOBE)]));
        assert_eq!(changed, [(F5, 123), (UP, 0)]);
    }
}
