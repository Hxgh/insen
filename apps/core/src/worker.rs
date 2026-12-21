use crate::{
    Core,
    bluetooth::Event,
    mapping::Controller,
    output::{self, Output},
    session::VoiceSession,
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Bridge {
    id: Option<String>,
    voice: VoiceSession,
    output: Option<Output>,
    pcm: Vec<f32>,
    voice_mapped: bool,
    pending_mapping: bool,
    draining: Option<Instant>,
    empty_since: Option<Instant>,
    check_at: Option<Instant>,
}

impl Bridge {
    fn release_voice_key(&mut self, mapping: &Controller) {
        if self.voice_mapped {
            self.voice_mapped = false;
            mapping.voice(false);
        }
    }

    fn handle(&mut self, event: Event, core: &Core, mapping: &Controller, now: Instant) {
        match event {
            Event::Devices(devices) => core.update(|s| {
                if s.devices != devices {
                    s.devices = devices;
                }
            }),
            Event::State(connection) => {
                if self.id.is_some() {
                    mapping.configure(None, Default::default());
                }
                *self = Self::default();
                core.update(|s| {
                    s.connection = connection.into();
                    s.device_name = None;
                    s.active_device = None;
                    if connection != "connecting" && connection != "discovering" {
                        s.devices.clear();
                    }
                    s.battery = None;
                    s.power = None;
                    s.level = 0;
                    s.streaming = false;
                    s.mapping = "offline".into();
                });
            }
            Event::Ready {
                id,
                name,
                model,
                caps,
            } => {
                if let Err(err) = core.remember(id.clone(), model.clone()) {
                    eprintln!("无法记住遥控器：{err}");
                }
                self.id = Some(id.clone());
                self.voice.ready(caps);
                self.pending_mapping = true;
                let available = output::available();
                core.update(|s| {
                    s.connection = "ready".into();
                    s.active_device = Some(id);
                    s.device_name = Some(name);
                    s.model = model;
                    s.mic_available = available;
                    s.mapping = "pending".into();
                });
            }
            Event::Battery(value) => core.update(|s| s.battery = Some(value.min(100))),
            Event::Power(power) => core.update(|s| s.power = power),
            Event::UpdateMapping => self.pending_mapping = true,
            Event::Control(data) => self.voice.control(&data, now),
            Event::Audio(data) => {
                self.voice
                    .audio_into(&data, now, core.gain(), &mut self.pcm);
                self.sync(core, mapping, now);
                if !self.pcm.is_empty()
                    && let Some(out) = self.output.as_mut()
                {
                    let written = out.push(&self.pcm);
                    let peak = self.pcm[..written]
                        .iter()
                        .fold(0.0_f32, |p, x| p.max(x.abs()));
                    core.level((100.0 * peak.sqrt()).round() as u8);
                }
                return;
            }
            Event::Shutdown(_) => unreachable!(),
        }
        self.sync(core, mapping, now);
    }

    fn sync(&mut self, core: &Core, mapping: &Controller, now: Instant) {
        self.voice.expire(now);
        if self.voice.active() {
            if self.check_at.is_none() {
                // A second press can reuse the output while the last syllable drains.
                if self.draining.take().is_some() {
                    self.release_voice_key(mapping);
                }
                self.empty_since = None;
                if self.output.is_none() {
                    self.output = Output::open().ok();
                }
                // Only hold a custom voice shortcut when the virtual microphone actually opened.
                if self.output.is_some() {
                    self.voice_mapped = true;
                    mapping.voice(true);
                }
                self.check_at = Some(now + Duration::from_millis(500));
                core.update(|s| {
                    s.mic_available = self.output.is_some();
                    s.streaming = self.output.is_some();
                });
            } else if self.check_at.is_some_and(|next| now >= next) {
                self.check_at = Some(now + Duration::from_millis(500));
                if self.output.as_ref().is_some_and(|out| !out.healthy()) {
                    self.output = None;
                    self.release_voice_key(mapping);
                    core.update(|s| {
                        s.streaming = false;
                        s.mic_available = false;
                        s.level = 0;
                    });
                }
            }
            return;
        }

        if self.check_at.take().is_some() {
            core.update(|s| {
                s.streaming = false;
                s.level = 0;
            });
            if let Some(out) = self.output.as_mut() {
                // Flush the FIR delay line before waiting for the last render cycle.
                out.push(&[0.; 21]);
                self.draining = Some(now);
            } else {
                self.release_voice_key(mapping);
            }
        }
        if let (Some(start), Some(out)) = (self.draining, self.output.as_ref()) {
            let finished = out.drained()
                && now.duration_since(*self.empty_since.get_or_insert(now))
                    >= Duration::from_millis(50);
            if finished || now.duration_since(start) > Duration::from_millis(700) || !out.healthy()
            {
                self.output = None;
                self.draining = None;
                self.empty_since = None;
                self.release_voice_key(mapping);
            }
        }
        if self.pending_mapping && self.draining.is_none() {
            self.pending_mapping = false;
            mapping.configure(self.id.clone(), core.status().bindings);
        }
    }
}

/// The worker sleeps indefinitely outside a voice session. No settings process
/// or WebView is needed to drive the Bluetooth → audio path.
pub fn run(core: Core, rx: Receiver<Event>) {
    let available = output::available();
    core.update(|s| s.mic_available = available);
    let mut bridge = Bridge::default();
    let mapping = Controller::start(core.clone());
    loop {
        let next = if bridge.voice.active() || bridge.draining.is_some() {
            rx.recv_timeout(Duration::from_millis(25))
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        if let Ok(Event::Shutdown(done)) = next {
            drop(bridge);
            mapping.stop();
            let _ = done.send(());
            return;
        }
        let running = objc2::rc::autoreleasepool(|_| match next {
            Ok(event) => {
                bridge.handle(event, &core, &mapping, Instant::now());
                true
            }
            Err(RecvTimeoutError::Timeout) => {
                bridge.sync(&core, &mapping, Instant::now());
                true
            }
            Err(RecvTimeoutError::Disconnected) => false,
        });
        if !running {
            mapping.stop();
            break;
        }
    }
}
