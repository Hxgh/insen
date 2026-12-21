//! Device IO and synthetic keys have a dedicated queue. A pending key release
//! must never wait for an audio render cycle or a foreground WebView.
use crate::{
    Core,
    bindings::{Binding, Bindings, Button, Presses},
    bluetooth::Event,
    core::KeyPermission,
    shortcut::{self, Keyboard},
    voicekey::{self, Mapping},
};
use std::{
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Instant,
};

pub fn authorize(core: Core, permission: Option<KeyPermission>) {
    // Older settings clients requested the first missing permission implicitly.
    let request_input = match permission {
        Some(KeyPermission::InputMonitoring) => true,
        Some(KeyPermission::Accessibility) => false,
        None => core.status().mapping != "accessibility",
    };
    dispatch2::DispatchQueue::main().exec_async(move || {
        let (ok, panel) = if request_input {
            (
                voicekey::input_allowed() || voicekey::request_input(),
                "Privacy_ListenEvent",
            )
        } else {
            (
                shortcut::allowed() || shortcut::request_access(),
                "Privacy_Accessibility",
            )
        };
        if !ok {
            let _ = std::process::Command::new("/usr/bin/open")
                .arg(format!(
                    "x-apple.systempreferences:com.apple.preference.security?{panel}"
                ))
                .status();
        }
        let _ = core.events().send(Event::UpdateMapping);
    });
}

enum Message {
    Configure(Option<String>, Bindings),
    Voice(bool),
    Report(u64, Option<Vec<Button>>),
    Stop,
}

pub struct Controller {
    tx: Sender<Message>,
    thread: thread::JoinHandle<()>,
}

impl Controller {
    pub fn start(core: Core) -> Self {
        let (tx, rx) = mpsc::channel();
        let reports = tx.clone();
        let thread = thread::Builder::new()
            .name("shortcuts".into())
            .spawn(move || {
                let mut active = Active::default();
                let mut current_id = None;
                let mut timeout = None;
                loop {
                    let result = match timeout {
                        Some(delay) => rx.recv_timeout(delay),
                        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    if matches!(
                        result,
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected)
                    ) {
                        objc2::rc::autoreleasepool(|_| active.reset());
                        break;
                    }
                    objc2::rc::autoreleasepool(|_| {
                        match result {
                            Ok(Message::Configure(id, bindings)) => {
                                let monitor = voicekey::input_allowed();
                                let state = active.configure(id.as_deref(), &bindings, &reports);
                                core.update(|s| {
                                    s.input_monitoring = monitor;
                                    s.pressed.clear();
                                    if id != current_id {
                                        s.last_press = None;
                                    }
                                    s.blocked_buttons.clear();
                                    if s.bindings == bindings && s.connection == "ready" {
                                        s.mapping = state.unwrap_or_else(|error| error).into();
                                        if matches!(s.mapping.as_str(), "input" | "accessibility") {
                                            s.blocked_buttons = bindings
                                                .iter()
                                                .filter_map(|(&button, binding)| {
                                                    (voicekey::native_rule(button, binding)
                                                        .is_none()
                                                        && (button != Button::Voice
                                                            || s.mapping == "accessibility"))
                                                        .then_some(button)
                                                })
                                                .collect();
                                        }
                                    }
                                });
                                current_id = id;
                                // Configure already attempted to release held keys. A failed
                                // release must not recursively queue another configuration.
                                timeout = None;
                                return;
                            }
                            Ok(Message::Voice(active_now)) => {
                                active.presses.voice(active_now, Instant::now());
                            }
                            Ok(Message::Report(generation, report))
                                if active.generation == generation =>
                            {
                                if let Some(buttons) = report {
                                    active.presses.change(&buttons, Instant::now());
                                    core.update(|s| {
                                        if let Some(&button) =
                                            buttons.iter().find(|b| !s.pressed.contains(b))
                                        {
                                            let seq =
                                                s.last_press.map_or(1, |(n, _)| n.wrapping_add(1));
                                            s.last_press = Some((seq, button));
                                        }
                                        s.pressed = buttons;
                                    });
                                } else {
                                    active.reset();
                                    core.update(|s| {
                                        s.pressed.clear();
                                        s.last_press = None;
                                        s.mapping = "device".into();
                                    });
                                }
                            }
                            _ => {}
                        }
                        let (keys, delay) =
                            active.presses.current(&active.bindings, Instant::now());
                        timeout = delay;
                        if !active.bindings.is_empty() && !active.keyboard.sync(&keys) {
                            timeout = None;
                            active.reset();
                            let _ = core.events().send(Event::UpdateMapping);
                        }
                    });
                }
            })
            .expect("无法启动按键线程");
        Self { tx, thread }
    }

    pub fn configure(&self, device: Option<String>, bindings: Bindings) {
        let _ = self.tx.send(Message::Configure(device, bindings));
    }

    pub fn voice(&self, active: bool) {
        let _ = self.tx.send(Message::Voice(active));
    }

    pub fn stop(self) {
        let _ = self.tx.send(Message::Stop);
        let _ = self.thread.join();
    }
}

#[derive(Default)]
struct Active {
    device: Mapping,
    keyboard: Keyboard,
    presses: Presses,
    generation: u64,
    bindings: Bindings,
}

impl Active {
    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.presses = Presses::default();
        self.keyboard.sync(&[]);
        self.device.restore();
        self.bindings.clear();
    }

    fn configure(
        &mut self,
        id: Option<&str>,
        bindings: &Bindings,
        tx: &Sender<Message>,
    ) -> Result<&'static str, &'static str> {
        self.reset();
        let Some(id) = id else { return Ok("offline") };
        let mut native = Vec::new();
        let mut software = bindings.clone();
        software.retain(|&button, binding| {
            if let Some(rule) = voicekey::native_rule(button, binding) {
                native.push(rule);
                return false;
            }
            true
        });
        let mut missing = None;
        if !software.is_empty() && !shortcut::allowed() {
            software.clear();
            missing = Some("accessibility");
        } else if software.keys().any(|b| *b != Button::Voice) && !voicekey::input_allowed() {
            software.retain(|b, _| *b == Button::Voice);
            missing = Some("input");
        }
        let buttons: Vec<_> = software.keys().copied().collect();
        let generation = self.generation;
        let tx = tx.clone();
        let report = move |buttons| {
            let _ = tx.send(Message::Report(generation, buttons));
        };
        if let Err(error) = self.device.apply(id, &buttons, &native, report.clone()) {
            // An unrelated shortcut conflict must not cost us push-to-talk.
            if bindings.get(&Button::Voice) == Some(&Binding::native_fn()) {
                native.truncate(1); // Voice sorts first in Bindings.
                self.device.apply(id, &[], &native, report)?;
            }
            return Err(error);
        }
        self.bindings = software;
        if let Some(reason) = missing {
            return Err(reason);
        }
        Ok(if bindings.is_empty() {
            "inactive"
        } else {
            "ready"
        })
    }
}
