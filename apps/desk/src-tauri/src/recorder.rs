//! The recorder only consumes events delivered to the active settings window.
//! It never asks for Input Monitoring or observes other applications.
use block2::RcBlock;
use insen_core::bindings::{Binding, Mode};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSEventType,
};
use serde::Serialize;
use std::{
    cell::RefCell,
    ptr::{self, NonNull},
};
use tauri::{Emitter, WebviewWindow, WindowEvent};

#[derive(Clone, Serialize)]
struct Update {
    state: &'static str,
    keys: Vec<u16>,
}

#[derive(Default)]
struct Chord {
    held: Vec<u16>,
    keys: Vec<u16>,
}

impl Chord {
    fn new(with_fn: bool) -> Self {
        Self {
            keys: if with_fn { vec![63] } else { vec![] },
            ..Self::default()
        }
    }

    fn edge(&mut self, key: u16, down: bool) -> Option<&'static str> {
        if !down {
            let i = self.held.iter().position(|k| *k == key)?;
            self.held.remove(i);
            return self.held.is_empty().then_some("done");
        }
        if key == 53 {
            return Some("cancel");
        }
        if self.held.contains(&key) {
            return None;
        }
        self.held.push(key);
        if !self.keys.contains(&key) {
            self.keys.push(key);
            self.keys.sort_by_key(|k| !matches!(*k, 54..=56 | 58..=63));
        }
        let binding = Binding {
            keys: self.keys.clone(),
            mode: Mode::Hold,
        };
        Some(if binding.valid() {
            "preview"
        } else {
            "invalid"
        })
    }

    fn event(&mut self, event: &NSEvent) -> Option<Update> {
        let key = event.keyCode();
        let down = match event.r#type() {
            NSEventType::KeyDown if !event.isARepeat() => true,
            NSEventType::KeyUp => false,
            NSEventType::FlagsChanged => {
                let flag = match key {
                    54 | 55 => Flags::Command,
                    56 | 60 => Flags::Shift,
                    58 | 61 => Flags::Option,
                    59 | 62 => Flags::Control,
                    63 => Flags::Function,
                    _ => return None,
                };
                // Both sides share the same flag. The changed key identifies
                // which physical side toggled, even while its twin stays down.
                event.modifierFlags().contains(flag) && !self.held.contains(&key)
            }
            _ => return None,
        };
        let state = self.edge(key, down)?;
        let keys = if matches!(state, "preview" | "done") {
            self.keys.clone()
        } else {
            vec![]
        };
        Some(Update { state, keys })
    }
}

thread_local! {
    static SESSION: RefCell<Option<Chord>> = const { RefCell::new(None) };
    static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

fn cancel(window: &WebviewWindow) {
    if SESSION.take().is_some() {
        let _ = window.emit(
            "shortcut",
            Update {
                state: "cancel",
                keys: vec![],
            },
        );
    }
}

pub fn install(window: WebviewWindow) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(native) = window.ns_window() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let target = window.clone();
    let handler = RcBlock::new(move |raw: NonNull<NSEvent>| {
        if SESSION.with_borrow(Option::is_none) {
            return raw.as_ptr();
        }
        let Some(key_window) = app
            .keyWindow()
            .filter(|w| app.isActive() && Retained::as_ptr(w).cast_mut().cast() == native)
        else {
            cancel(&target);
            return raw.as_ptr();
        };
        // SAFETY: AppKit borrows this event for the lifetime of the local callback.
        let event = unsafe { raw.as_ref() };
        if event.windowNumber() > 0 && event.windowNumber() != key_window.windowNumber() {
            return raw.as_ptr();
        }
        if let Some(update) = SESSION.with_borrow_mut(|s| s.as_mut()?.event(event)) {
            if update.state != "preview" {
                SESSION.take();
            }
            let _ = target.emit("shortcut", update);
        }
        ptr::null_mut()
    });
    let mask = NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
    // SAFETY: Return the original event or null to consume it.
    MONITOR.set(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) });
    let target = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Focused(false) => cancel(&target),
        WindowEvent::Destroyed => {
            SESSION.take();
            if let Some(token) = MONITOR.take() {
                // SAFETY: The token is removed once, on the same AppKit UI thread.
                unsafe { NSEvent::removeMonitor(&token) };
            }
        }
        _ => {}
    });
}

#[tauri::command]
pub fn record_shortcut(window: WebviewWindow, active: bool, with_fn: bool) -> Result<(), String> {
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            SESSION.set(active.then(|| Chord::new(with_fn)));
            if active
                && (MONITOR.with_borrow(Option::is_none) || !target.is_focused().unwrap_or(false))
            {
                cancel(&target);
            } else if active && with_fn {
                let _ = target.emit(
                    "shortcut",
                    Update {
                        state: "preview",
                        keys: vec![63],
                    },
                );
            }
        })
        .map_err(|_| "无法录入快捷键".into())
}

#[cfg(test)]
mod tests {
    use super::Chord;

    #[test]
    fn records_a_single_modifier_on_either_side() {
        for key in [54, 55, 56, 60, 58, 61, 59, 62, 63] {
            let mut chord = Chord::default();
            assert_eq!(chord.edge(key, false), None);
            assert_eq!(chord.edge(key, true), Some("preview"));
            assert_eq!(chord.edge(key, true), None);
            assert_eq!(chord.edge(key, false), Some("done"));
            assert_eq!(chord.keys, [key]);
        }
    }

    #[test]
    fn fn_can_be_physical_or_virtual() {
        for physical in [true, false] {
            let mut chord = Chord::new(!physical);
            if physical {
                chord.edge(63, true);
            }
            chord.edge(62, true);
            chord.edge(49, true);
            assert_eq!(chord.edge(62, false), None);
            if physical {
                assert_eq!(chord.edge(63, false), None);
            }
            assert_eq!(chord.edge(49, false), Some("done"));
            assert_eq!(chord.keys, [63, 62, 49]);
        }
    }

    #[test]
    fn escape_cancels_and_invalid_chords_never_commit() {
        let mut chord = Chord::default();
        chord.edge(55, true);
        assert_eq!(chord.edge(53, true), Some("cancel"));
        let mut chord = Chord::default();
        chord.edge(4, true);
        assert_eq!(chord.edge(5, true), Some("invalid"));
        let mut chord = Chord::new(true);
        for key in [54, 55, 56, 58, 59] {
            assert_eq!(chord.edge(key, true), Some("preview"));
        }
        assert_eq!(chord.edge(60, true), Some("invalid"));
    }
}
