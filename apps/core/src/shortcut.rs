//! Submit only the edges owned by configured remote buttons. No keyboard tap.

use std::ffi::c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn CGEventSourceCreate(state: i32) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(source: *const c_void, code: u16, down: bool) -> *mut c_void;
    fn CGEventSetType(event: *mut c_void, kind: u32);
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

pub fn allowed() -> bool {
    unsafe { AXIsProcessTrusted() || CGPreflightPostEventAccess() }
}

/// Only call in response to an explicit user action in Settings.
pub fn request_access() -> bool {
    unsafe { CGRequestPostEventAccess() }
}

const FN: u64 = 1 << 23;
const NUMERIC_PAD: u64 = 1 << 21;

// Generic flags and device-side bits from IOLLEvent.h. Some input methods
// distinguish left and right modifiers even when used without a primary key.
fn modifier(key: u16) -> u64 {
    match key {
        59 => (1 << 18) | 0x0001, // Control
        62 => (1 << 18) | 0x2000,
        56 => (1 << 17) | 0x0002, // Shift
        60 => (1 << 17) | 0x0004,
        58 => (1 << 19) | 0x0020, // Option
        61 => (1 << 19) | 0x0040,
        55 => (1 << 20) | 0x0008, // Command
        54 => (1 << 20) | 0x0010,
        63 => FN,
        _ => 0,
    }
}

#[derive(Debug, PartialEq)]
struct Edge {
    key: u16,
    down: bool,
    flags: u64,
}

impl Edge {
    fn new(key: u16, down: bool, held: &[u16]) -> Self {
        // Navigation flags describe this event only. They must not turn the
        // following keystroke into an unintended Fn combination.
        let extra = if (123..=126).contains(&key) {
            FN | NUMERIC_PAD
        } else {
            0
        };
        let flags = held.iter().fold(extra, |bits, &k| bits | modifier(k));
        Self { key, down, flags }
    }
}

struct Event(*mut c_void);

impl Event {
    fn prepare(edge: Edge) -> Option<Self> {
        // Use the HID system state, matching RemoteMic's software key path.
        unsafe {
            let source = CGEventSourceCreate(1);
            if source.is_null() {
                return None;
            }
            let raw = CGEventCreateKeyboardEvent(source, edge.key, edge.down);
            CFRelease(source);
            if raw.is_null() {
                return None;
            }
            if modifier(edge.key) != 0 {
                CGEventSetType(raw, 12); // kCGEventFlagsChanged
            }
            CGEventSetFlags(raw, edge.flags);
            Some(Self(raw))
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

#[derive(Default)]
struct State {
    held: Vec<u16>,
}

#[derive(Default)]
pub struct Keyboard(State);

impl Keyboard {
    /// The caller supplies the union of all active chords, modifiers first.
    /// Success means submission to Quartz, not acceptance by a particular app.
    pub fn sync(&mut self, pressed: &[u16]) -> bool {
        self.0.transition(pressed, |edges| {
            if !allowed() {
                return false;
            }
            // Allocate the entire batch before pressing any modifier.
            let Some(events) = edges
                .into_iter()
                .map(Event::prepare)
                .collect::<Option<Vec<_>>>()
            else {
                return false;
            };
            for event in events {
                // SAFETY: kCGHIDEventTap = 0. The event lives through the call.
                unsafe { CGEventPost(0, event.0) };
            }
            true
        })
    }
}

impl State {
    fn transition(&mut self, pressed: &[u16], submit: impl FnOnce(Vec<Edge>) -> bool) -> bool {
        let mut next = self.held.clone();
        let mut edges = Vec::new();
        for i in (0..next.len()).rev() {
            if !pressed.contains(&next[i]) {
                let key = next.remove(i);
                edges.push(Edge::new(key, false, &next));
            }
        }
        for &key in pressed {
            if !next.contains(&key) {
                next.push(key);
                edges.push(Edge::new(key, true, &next));
            }
        }
        if !edges.is_empty() && !submit(edges) {
            return false;
        }
        self.held = next;
        true
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.sync(&[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(k: &mut State, keys: &[u16]) -> Vec<(u16, bool, u64)> {
        let mut result = Vec::new();
        assert!(k.transition(keys, |edges| {
            result.extend(edges.into_iter().map(|e| (e.key, e.down, e.flags)));
            true
        }));
        result
    }

    #[test]
    fn chord_stays_down_and_releases_in_reverse() {
        let mut k = State::default();
        let flags = FN | 0x42000;
        assert_eq!(
            apply(&mut k, &[63, 62, 49]),
            [(63, true, FN), (62, true, flags), (49, true, flags),]
        );
        assert!(apply(&mut k, &[63, 62, 49]).is_empty());
        assert_eq!(
            apply(&mut k, &[]),
            [(49, false, flags), (62, false, FN), (63, false, 0),]
        );
        assert!(apply(&mut k, &[]).is_empty());
    }

    #[test]
    fn shared_modifier_is_retained_until_the_last_button_is_released() {
        let mut k = State::default();
        let cmd = modifier(55);
        apply(&mut k, &[55, 8]);
        assert_eq!(apply(&mut k, &[55, 9]), [(8, false, cmd), (9, true, cmd)]);
        assert_eq!(apply(&mut k, &[]), [(9, false, cmd), (55, false, 0)]);
    }

    #[test]
    fn each_side_has_independent_flags() {
        for (left, right) in [(59, 62), (55, 54), (58, 61), (56, 60)] {
            let mut k = State::default();
            let (l, r) = (modifier(left), modifier(right));
            assert_ne!(l, r);
            assert_eq!(
                apply(&mut k, &[left, right]),
                [(left, true, l), (right, true, l | r)]
            );
            assert_eq!(apply(&mut k, &[right]), [(left, false, r)]);
            assert_eq!(apply(&mut k, &[]), [(right, false, 0)]);
        }
    }

    #[test]
    fn navigation_flags_do_not_leak_into_next_chord() {
        let mut k = State::default();
        apply(&mut k, &[123]);
        assert_eq!(
            apply(&mut k, &[0]),
            [(123, false, FN | NUMERIC_PAD), (0, true, 0)]
        );
        apply(&mut k, &[]);
    }

    #[test]
    fn failed_submission_can_retry_release() {
        let mut k = State::default();
        assert!(!k.transition(&[55, 54], |_| false));
        assert!(k.held.is_empty());
        apply(&mut k, &[63]);
        assert!(!k.transition(&[], |_| false));
        assert_eq!(apply(&mut k, &[]), [(63, false, 0)]);
    }
}
