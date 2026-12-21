use crate::{
    bindings::{Binding, Bindings, Button},
    bluetooth::Event,
    config::{Config, MAX_GAIN},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::sync::{OnceLock, atomic::AtomicUsize};
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum CoreCommand {
    Status,
    RefreshDevices,
    SelectDevice {
        id: String,
    },
    SetGain {
        percent: u16,
    },
    SetBinding {
        button: Button,
        binding: Option<Binding>,
    },
    ResetBindings,
    #[cfg(target_os = "macos")]
    UseAsInput,
    RetryMapping,
    AuthorizeMapping {
        #[serde(default)]
        permission: Option<KeyPermission>,
    },
    CheckPermissions,
    Subscribe,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyPermission {
    Accessibility,
    InputMonitoring,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreStatus {
    pub connection: String,
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub battery: Option<u8>,
    #[serde(default)]
    pub power: Option<crate::bluetooth::Power>,
    pub saved: bool,
    #[serde(default)]
    pub devices: Vec<(String, String)>,
    #[serde(default)]
    pub active_device: Option<String>,
    pub streaming: bool,
    pub mic_available: bool,
    #[serde(default)]
    pub default_input: Option<bool>,
    /// Permission to observe the selected remote, independent of shortcut posting.
    #[serde(default)]
    pub input_monitoring: bool,
    #[serde(default)]
    pub accessibility: Option<bool>,
    #[serde(default)]
    pub bluetooth_permission: Option<bool>,
    pub level: u8,
    pub gain: u16,
    pub bindings: Bindings,
    pub mapping: String,
    #[serde(default)]
    pub blocked_buttons: Vec<Button>,
    #[serde(default)]
    pub pressed: Vec<Button>,
    #[serde(default)]
    pub last_press: Option<(u32, Button)>,
}

#[cfg(target_os = "macos")]
impl CoreStatus {
    fn needs_remap(&self, monitor: bool, retry: bool, can_post: bool) -> bool {
        // On focus, keep receiving reports if the missing permission has not
        // changed. Only reconnect a working listener when a grant has changed.
        self.connection == "ready"
            && self.mapping != "pending"
            && (monitor != self.input_monitoring
                || self.accessibility.is_some_and(|old| old != can_post)
                || match self.mapping.as_str() {
                    "accessibility" => can_post,
                    "input" => monitor && !self.blocked_buttons.is_empty(),
                    _ => retry,
                })
    }
}

struct Shared {
    #[cfg(target_os = "macos")]
    last_probe: Mutex<Option<std::time::Instant>>,
    #[cfg(target_os = "macos")]
    last_level_notify: Mutex<Option<std::time::Instant>>,
    #[cfg(target_os = "macos")]
    subscribers: AtomicUsize,
    #[cfg(target_os = "macos")]
    on_settings_active: OnceLock<fn()>,
    dir: PathBuf,
    config: Mutex<Config>,
    status: Mutex<CoreStatus>,
    version: Mutex<u64>,
    changed: Condvar,
    closing: AtomicBool,
    events: Sender<Event>,
    select_device: fn(Option<String>),
    refresh: fn(),
}

#[cfg(target_os = "macos")]
pub(crate) struct SubscriptionGuard(Core);

#[cfg(target_os = "macos")]
impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        self.0.0.subscribers.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub struct Core(Arc<Shared>);

impl Core {
    pub fn new(
        dir: PathBuf,
        select_device: fn(Option<String>),
        refresh: fn(),
    ) -> Result<(Self, Receiver<Event>)> {
        let config = Config::load(&dir)?;
        let status = CoreStatus {
            connection: "disconnected".into(),
            saved: config.preferred_device_id.is_some(),
            model: config.preferred_model.clone(),
            gain: config.gain_percent,
            bindings: config.bindings.clone(),
            mapping: "offline".into(),
            ..CoreStatus::default()
        };
        let (events, rx) = mpsc::channel();
        Ok((
            Self(Arc::new(Shared {
                #[cfg(target_os = "macos")]
                last_probe: Mutex::new(None),
                #[cfg(target_os = "macos")]
                last_level_notify: Mutex::new(None),
                #[cfg(target_os = "macos")]
                subscribers: AtomicUsize::new(0),
                #[cfg(target_os = "macos")]
                on_settings_active: OnceLock::new(),
                dir,
                config: Mutex::new(config),
                status: Mutex::new(status),
                version: Mutex::new(0),
                changed: Condvar::new(),
                closing: AtomicBool::new(false),
                events,
                select_device,
                refresh,
            })),
            rx,
        ))
    }

    #[cfg(target_os = "macos")]
    pub fn set_settings_active_hook(&self, hook: fn()) {
        let _ = self.0.on_settings_active.set(hook);
    }

    #[cfg(target_os = "macos")]
    fn notify_settings_active(&self) {
        if let Some(hook) = self.0.on_settings_active.get() {
            hook();
        }
    }

    fn notify_change(&self) {
        let mut version = self.0.version.lock().unwrap();
        *version = version.wrapping_add(1);
        self.0.changed.notify_all();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn snapshot(&self) -> (u64, CoreStatus) {
        let version = *self.0.version.lock().unwrap();
        (version, self.status())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn wait_change(&self, seen: u64, timeout: Duration) -> Option<(u64, CoreStatus)> {
        let mut version = self.0.version.lock().unwrap();
        if *version == seen && !self.0.closing.load(Ordering::Acquire) {
            let (guard, _) = self.0.changed.wait_timeout(version, timeout).unwrap();
            version = guard;
        }
        if self.0.closing.load(Ordering::Acquire) {
            return None;
        }
        let next = *version;
        drop(version);
        Some((next, self.status()))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn begin_subscription(&self) -> Option<SubscriptionGuard> {
        let was_active = self.settings_active();
        let prev = self
            .0
            .subscribers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 4).then_some(n + 1)
            })
            .ok()?;
        if prev == 0 && !was_active {
            self.notify_settings_active();
        }
        Some(SubscriptionGuard(self.clone()))
    }

    pub fn events(&self) -> Sender<Event> {
        self.0.events.clone()
    }

    pub fn preferred(&self) -> Option<String> {
        self.0.config.lock().unwrap().preferred_device_id.clone()
    }

    pub fn status(&self) -> CoreStatus {
        self.0.status.lock().unwrap().clone()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn settings_active(&self) -> bool {
        self.0.subscribers.load(Ordering::Acquire) > 0
            || self
                .0
                .last_probe
                .lock()
                .unwrap()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn gain(&self) -> u16 {
        self.0.status.lock().unwrap().gain
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut CoreStatus)) {
        let mut status = self.0.status.lock().unwrap();
        let before = status.clone();
        change(&mut status);
        if *status == before {
            return;
        }
        let refresh_shell = before.streaming != status.streaming
            || before.mic_available != status.mic_available
            || before.connection != status.connection;
        drop(status);
        self.notify_change();
        if refresh_shell {
            (self.0.refresh)();
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn level(&self, value: u8) {
        let changed = {
            let mut status = self.0.status.lock().unwrap();
            let diff = status.level != value;
            status.level = value;
            diff
        };
        if !changed {
            return;
        }
        let now = std::time::Instant::now();
        let should_notify = {
            let mut last = self.0.last_level_notify.lock().unwrap();
            if value == 0
                || last.is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(30))
            {
                *last = Some(now);
                true
            } else {
                false
            }
        };
        if should_notify {
            self.notify_change();
        }
    }

    fn configure(&self, edit: impl FnOnce(&mut Config)) -> Result<()> {
        let mut current = self.0.config.lock().unwrap();
        let mut next = current.clone();
        edit(&mut next);
        next.save(&self.0.dir)?;
        let mut status = self.0.status.lock().unwrap();
        status.gain = next.gain_percent;
        status.bindings.clone_from(&next.bindings);
        status.saved = next.preferred_device_id.is_some();
        status.model.clone_from(&next.preferred_model);
        *current = next;
        drop(status);
        drop(current);
        self.notify_change();
        Ok(())
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn remember(&self, id: String, model: Option<String>) -> Result<()> {
        if self.preferred().as_ref() != Some(&id) || self.status().model != model {
            self.configure(|c| {
                c.preferred_device_id = Some(id);
                c.preferred_model = model;
            })?;
        }
        Ok(())
    }

    pub fn execute(&self, command: CoreCommand) -> Result<CoreStatus> {
        #[cfg(target_os = "macos")]
        let (polling, retry) = (
            matches!(command, CoreCommand::Status),
            matches!(command, CoreCommand::RetryMapping),
        );
        match command {
            CoreCommand::Status
            | CoreCommand::RetryMapping
            | CoreCommand::CheckPermissions
            | CoreCommand::Subscribe => {}
            CoreCommand::RefreshDevices => (self.0.select_device)(None),
            #[cfg(target_os = "macos")]
            CoreCommand::UseAsInput => crate::output::use_as_input().map_err(anyhow::Error::msg)?,
            CoreCommand::SelectDevice { id } => {
                let status = self.status();
                anyhow::ensure!(
                    status.connection == "ready"
                        && !status.streaming
                        && status.devices.iter().any(|(candidate, _)| candidate == &id),
                    "遥控器当前不可用"
                );
                if status.active_device.as_ref() != Some(&id) {
                    (self.0.select_device)(Some(id));
                }
            }
            CoreCommand::SetGain { percent } => {
                self.configure(|c| c.gain_percent = percent.min(MAX_GAIN))?;
            }
            CoreCommand::SetBinding { .. } | CoreCommand::ResetBindings => {
                if let CoreCommand::SetBinding { button, binding } = command {
                    anyhow::ensure!(binding.as_ref().is_none_or(Binding::valid), "无效快捷键");
                    self.configure(|c| c.set_binding(button, binding))?;
                } else {
                    self.configure(Config::reset_bindings)?;
                }
                self.update(|s| {
                    s.mapping = if s.connection == "ready" {
                        "pending"
                    } else {
                        "offline"
                    }
                    .into()
                });
                self.0.events.send(Event::UpdateMapping)?;
            }
            CoreCommand::AuthorizeMapping { permission } => {
                #[cfg(target_os = "macos")]
                crate::mapping::authorize(self.clone(), permission);
                #[cfg(not(target_os = "macos"))]
                let _ = permission;
            }
        }
        let status = self.status();
        #[cfg(target_os = "macos")]
        {
            let was_active = self.settings_active();
            let mut probe = self.0.last_probe.lock().unwrap();
            if polling && probe.is_some_and(|time| time.elapsed() < Duration::from_secs(1)) {
                return Ok(status);
            }
            *probe = Some(std::time::Instant::now());
            drop(probe);
            if !was_active {
                self.notify_settings_active();
            }
            self.probe_environment(retry)?;
            Ok(self.status())
        }
        #[cfg(not(target_os = "macos"))]
        Ok(status)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn probe_environment(&self, retry: bool) -> Result<()> {
        let status = self.status();
        let monitor = crate::voicekey::input_allowed();
        let can_post = crate::shortcut::allowed();
        let bluetooth = crate::platform::macos::bluetooth_permission();
        let remap = status.needs_remap(monitor, retry, can_post);
        self.update(|s| {
            s.input_monitoring = monitor;
            s.accessibility = Some(can_post);
            s.bluetooth_permission = bluetooth;
            if remap && s.connection == "ready" {
                s.mapping = "pending".into();
            }
        });
        if remap {
            self.0.events.send(Event::UpdateMapping)?;
        }
        if status.connection != "ready" || status.streaming {
            return Ok(());
        }
        let input = crate::output::default_input();
        self.update(|s| {
            if s.connection == "ready" && !s.streaming {
                s.default_input = input;
                s.mic_available = input.is_some();
            }
        });
        Ok(())
    }

    pub fn shutdown(&self) {
        self.0.closing.store(true, Ordering::Release);
        self.0.changed.notify_all();
        let (done, wait) = mpsc::channel();
        if self.0.events.send(Event::Shutdown(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_status_defaults_to_no_input_monitoring() {
        let mut json = serde_json::to_value(CoreStatus::default()).unwrap();
        assert_eq!(
            json.as_object_mut().unwrap().remove("inputMonitoring"),
            Some(false.into())
        );
        assert!(
            !serde_json::from_value::<CoreStatus>(json)
                .unwrap()
                .input_monitoring
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn monitoring_tracks_permission_edges_even_without_shortcuts() {
        let mut status = CoreStatus {
            connection: "ready".into(),
            mapping: "inactive".into(),
            ..CoreStatus::default()
        };
        assert!(status.needs_remap(true, false, false));
        status.input_monitoring = true;
        assert!(!status.needs_remap(true, false, false));
        assert!(status.needs_remap(false, false, false));
        status.mapping = "accessibility".into();
        assert!(!status.needs_remap(true, true, false));
        assert!(status.needs_remap(true, true, true));
        status.mapping = "ready".into();
        status.accessibility = Some(true);
        assert!(!status.needs_remap(true, false, true));
        assert!(status.needs_remap(true, false, false));
        status.mapping = "pending".into();
        assert!(!status.needs_remap(true, true, true));
    }

    #[test]
    fn permission_requests_are_explicit_and_backward_compatible() {
        let parse = serde_json::from_str::<CoreCommand>;
        assert!(matches!(
            parse(r#"{"type":"authorizeMapping","permission":"inputMonitoring"}"#).unwrap(),
            CoreCommand::AuthorizeMapping {
                permission: Some(KeyPermission::InputMonitoring)
            }
        ));
        assert!(matches!(
            parse(r#"{"type":"authorizeMapping"}"#).unwrap(),
            CoreCommand::AuthorizeMapping { permission: None }
        ));
        assert!(parse(r#"{"type":"authorizeMapping","permission":"unknown"}"#).is_err());
        assert!(matches!(
            parse(r#"{"type":"checkPermissions"}"#).unwrap(),
            CoreCommand::CheckPermissions
        ));
    }

    #[test]
    fn switch_rejects_unknown_devices_and_keeps_preferences_until_handshake() {
        let tmp = tempfile::tempdir().unwrap();
        let new = || Core::new(tmp.path().to_owned(), |_| {}, || {}).unwrap();
        let (core, events) = new();
        if cfg!(target_os = "macos") {
            assert_eq!(core.status().bindings, Config::default().bindings);
        } else {
            assert!(core.status().bindings.is_empty());
        }
        core.remember("remote".into(), Some("RC003".into()))
            .unwrap();
        core.execute(CoreCommand::SetGain { percent: 900 }).unwrap();
        core.execute(CoreCommand::SetBinding {
            button: Button::Voice,
            binding: Some(Binding::native_fn()),
        })
        .unwrap();
        assert!(matches!(events.recv().unwrap(), Event::UpdateMapping));
        assert_eq!(new().0.preferred().as_deref(), Some("remote"));
        assert_eq!(new().0.status().model.as_deref(), Some("RC003"));
        core.update(|s| {
            s.connection = "ready".into();
            s.devices = vec![("other".into(), "MI RC".into())];
        });
        let select = |id: &str| core.execute(CoreCommand::SelectDevice { id: id.into() });
        assert!(select("unknown").is_err());
        assert!(select("other").is_ok());
        core.update(|s| s.streaming = true);
        assert!(select("other").is_err());
        let saved = new().0.status();
        assert_eq!(saved.gain, MAX_GAIN);
        assert!(saved.saved);
        assert_eq!(saved.model.as_deref(), Some("RC003"));
        assert_eq!(saved.bindings[&Button::Voice], Binding::native_fn());
    }

    #[test]
    fn migrate_legacy_fn_then_remove_it_permanently() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.json"),
            r#"{"voice_key":true,"gain_percent":135}"#,
        )
        .unwrap();
        let (core, _rx) = Core::new(tmp.path().to_owned(), |_| {}, || {}).unwrap();
        assert_eq!(core.status().bindings[&Button::Voice], Binding::native_fn());
        core.execute(CoreCommand::SetBinding {
            button: Button::Voice,
            binding: None,
        })
        .unwrap();
        let next = Config::load(tmp.path()).unwrap();
        assert!(!next.bindings.contains_key(&Button::Voice));
        assert_eq!(next.gain_percent, 135);
    }

    #[test]
    fn upgrade_empty_bindings_and_remember_cleared_preset() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.json"),
            r#"{"preferred_model":"RC003","preferred_device_id":"remote","bindings":{}}"#,
        )
        .unwrap();
        let (core, _rx) = Core::new(tmp.path().to_owned(), |_| {}, || {}).unwrap();
        let status = core.status();
        assert_eq!(status.bindings, Config::default().bindings);
        assert_eq!(status.model.as_deref(), Some("RC003"));
        core.execute(CoreCommand::SetBinding {
            button: Button::Voice,
            binding: None,
        })
        .unwrap();
        core.execute(CoreCommand::SetGain { percent: 120 }).unwrap();
        let reloaded = Config::load(tmp.path()).unwrap();
        assert!(!reloaded.bindings.contains_key(&Button::Voice));
        assert_eq!(reloaded.preferred_device_id.as_deref(), Some("remote"));
    }

    #[test]
    fn preserve_explicit_opt_out_and_existing_shortcuts() {
        let tmp = tempfile::tempdir().unwrap();
        let load = |json: &str| {
            std::fs::write(tmp.path().join("config.json"), json).unwrap();
            Config::load(tmp.path()).unwrap().bindings
        };
        assert!(!load(r#"{"voice_key":false}"#).contains_key(&Button::Voice));
        let other = load(r#"{"bindings":{"home":{"keys":[55,8],"mode":"tap"}}}"#);
        assert_eq!(other[&Button::Home].keys, [55, 8]);
        assert_eq!(
            other.get(&Button::Voice),
            Config::default().bindings.get(&Button::Voice)
        );
        let custom = load(r#"{"bindings":{"voice":{"keys":[62,49],"mode":"tap"}}}"#);
        assert_eq!(custom[&Button::Voice].keys, [62, 49]);
        assert_eq!(custom[&Button::Voice].mode, crate::bindings::Mode::Tap);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn presets_are_valid_and_cleared_buttons_stay_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        assert_eq!(config.bindings.len(), 6);
        assert!(config.bindings.values().all(Binding::valid));
        config.set_binding(Button::Back, None);
        config.save(tmp.path()).unwrap();
        assert_eq!(Config::load(tmp.path()).unwrap().bindings, config.bindings);
    }

    #[test]
    fn reset_keys_restores_only_platform_defaults_in_one_update() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.set_binding(Button::Voice, None);
        config.set_binding(Button::Home, Some(Binding::native_fn()));
        config.preferred_device_id = Some("remote".into());
        config.preferred_model = Some("RC003".into());
        config.gain_percent = 165;
        config.save(tmp.path()).unwrap();
        let (core, rx) = Core::new(tmp.path().to_owned(), |_| {}, || {}).unwrap();
        core.update(|s| s.connection = "ready".into());
        let cmd = serde_json::from_str(r#"{"type":"resetBindings"}"#).unwrap();
        let status = core.execute(cmd).unwrap();
        assert_eq!(status.mapping, "pending");
        assert!(matches!(rx.try_recv(), Ok(Event::UpdateMapping)));
        assert!(rx.try_recv().is_err());
        let saved = Config::load(tmp.path()).unwrap();
        assert_eq!(status.bindings, Config::default().bindings);
        assert_eq!(saved.bindings, status.bindings);
        assert_eq!(saved.gain_percent, 165);
        assert_eq!(saved.preferred_device_id.as_deref(), Some("remote"));
        assert_eq!(saved.preferred_model.as_deref(), Some("RC003"));
    }

    #[test]
    fn mapping_commands_validate_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, _rx) = Core::new(tmp.path().to_owned(), |_| {}, || {}).unwrap();
        let command: CoreCommand = serde_json::from_str(
            r#"{"type":"setBinding","button":"volumeUp","binding":{"mode":"tap","keys":[63,49]}}"#,
        )
        .unwrap();
        let status = core.execute(command).unwrap();
        assert_eq!(status.bindings[&Button::VolumeUp].keys, [63, 49]);
        let bad = Binding {
            keys: vec![127],
            ..Binding::native_fn()
        };
        assert!(
            core.execute(CoreCommand::SetBinding {
                button: Button::VolumeUp,
                binding: Some(bad)
            })
            .is_err()
        );
        assert_eq!(core.status().bindings, status.bindings);
    }

    #[test]
    fn write_failure_does_not_change_live_gain() {
        let tmp = tempfile::tempdir().unwrap();
        let (core, _) = Core::new(tmp.path().join("absent"), |_| {}, || {}).unwrap();
        assert!(core.execute(CoreCommand::SetGain { percent: 0 }).is_err());
        assert_eq!(core.gain(), 100);
    }
}
