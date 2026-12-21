//! The central's nil dispatch queue, peripheral delegates and one-shot timers
//! all run on AppKit's main thread. Only owned values cross into the audio core.

use crate::{
    Core, admission,
    bluetooth::{Event, Power},
    protocol::{
        ATVV_AUDIO_UUID, ATVV_CONTROL_UUID, ATVV_SERVICE_UUID, ATVV_TRANSMIT_UUID, Capabilities,
        GET_CAPABILITIES_V10, MicCommand,
    },
};
use objc2::{
    AnyThread, DefinedClass, MainThreadOnly, Message, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject, sel,
};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerDelegate, CBCharacteristic,
    CBCharacteristicProperties as Flags, CBCharacteristicWriteType as Write, CBManagerState,
    CBPeripheral, CBPeripheralDelegate, CBPeripheralState, CBService, CBUUID,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSData, NSError, NSObject, NSObjectProtocol, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer,
};
use std::{cell::RefCell, ptr, sync::mpsc::Sender, time::Instant};

const INFO: &str = "180A";
const MODEL: &str = "2A24";
const BATTERY: &str = "180F";
const LEVEL: &str = "2A19";
const LEVEL_STATUS: &str = "2BED";
const RETRIES: [f64; 2] = [3.0, 10.0];
const REFRESH: f64 = 5.0;

pub struct Controller(Retained<InsenBluetooth>);

pub(crate) fn bluetooth_permission() -> Option<bool> {
    use objc2_core_bluetooth::{CBManager, CBManagerAuthorization};
    // SAFETY: the class property is read-only and never starts a manager or prompts.
    match unsafe { CBManager::authorization_class() } {
        CBManagerAuthorization::AllowedAlways => Some(true),
        CBManagerAuthorization::Denied | CBManagerAuthorization::Restricted => Some(false),
        _ => None,
    }
}

pub fn start(events: Sender<Event>, core: Core) -> Controller {
    let mtm = MainThreadMarker::new().expect("CoreBluetooth requires the main run loop");
    let delegate = InsenBluetooth::alloc(mtm).set_ivars(RefCell::new(Bridge {
        events,
        preferred: core.preferred(),
        core,
        skipped: None,
        target: None,
        attempts: 0,
        phase: Phase::Idle,
        timer: None,
        central: None,
        remote: None,
    }));
    // SAFETY: InsenBluetooth inherits NSObject.init.
    let delegate: Retained<InsenBluetooth> = unsafe { msg_send![super(delegate), init] };
    delegate.ivars().borrow_mut().begin(&delegate);
    Controller(delegate)
}

impl Controller {
    pub fn sync_settings(&self) {
        let mut state = self.0.ivars().borrow_mut();
        if state.phase == Phase::Ready {
            if let Some(remote) = state.remote.as_mut() {
                remote.read_power(true);
            }
            state.refresh_devices(&self.0);
        }
    }

    pub fn refresh_devices(&self) {
        let mut state = self.0.ivars().borrow_mut();
        // Keep the current audio subscription and any in-flight handshake intact.
        match state.phase {
            Phase::Ready | Phase::Waiting => state.refresh_devices(&self.0),
            Phase::Backoff | Phase::Idle | Phase::Power => state.restart(&self.0),
            _ => {}
        }
    }

    pub fn select_device(&self, id: String) {
        let mut state = self.0.ivars().borrow_mut();
        if state.phase != Phase::Ready
            || state
                .remote
                .as_ref()
                .is_some_and(|r| r.active_session.is_some() || r.id == id)
        {
            return;
        }
        state.target = Some(id);
        state.skipped = None;
        state.restart(&self.0);
    }

    pub fn suspend(&self) {
        let mut state = self.0.ivars().borrow_mut();
        if state.phase != Phase::Stopped {
            state.reset(Phase::Sleeping);
            state.emit(Event::State("disconnected"));
        }
    }

    pub fn resume(&self) {
        let mut state = self.0.ivars().borrow_mut();
        if state.phase == Phase::Sleeping {
            state.attempts = 0;
            state.begin(&self.0);
        }
    }

    pub fn stop(&self) {
        self.0.ivars().borrow_mut().reset(Phase::Stopped);
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Phase {
    Idle,
    Power,
    Waiting,
    Connecting,
    Discovering,
    Ready,
    Backoff,
    Sleeping,
    Stopped,
}

struct Bridge {
    events: Sender<Event>,
    core: Core,
    preferred: Option<String>,
    skipped: Option<String>,
    target: Option<String>,
    attempts: usize,
    phase: Phase,
    timer: Option<Retained<NSTimer>>,
    central: Option<Retained<CBCentralManager>>,
    remote: Option<Remote>,
}

struct Remote {
    device: Retained<CBPeripheral>,
    id: String,
    name: String,
    tx: Option<Retained<CBCharacteristic>>,
    audio: Option<Retained<CBCharacteristic>>,
    control: Option<Retained<CBCharacteristic>>,
    handshake: Handshake,
    battery: Option<u8>,
    battery_reader: Option<(Retained<CBCharacteristic>, Instant)>,
    power: PowerSync,
    power_reader: Option<Retained<CBCharacteristic>>,
    caps: Option<Capabilities>,
    active_session: Option<(u8, Instant)>,
}

#[derive(Default)]
struct Handshake {
    model: Option<&'static str>,
    audio_subscribed: bool,
    control_subscribed: bool,
    requested: bool,
}

impl Handshake {
    fn can_request(&self) -> bool {
        self.model.is_some() && self.audio_subscribed && self.control_subscribed && !self.requested
    }

    fn response(&self, bytes: &[u8]) -> Option<Capabilities> {
        let caps = Capabilities::parse(bytes).ok()?;
        (self.requested && caps.accepts_audio().is_ok()).then_some(caps)
    }
}

fn priority(id: &str, target: Option<&str>, preferred: Option<&str>, skipped: Option<&str>) -> u8 {
    if Some(id) == target {
        0
    } else if Some(id) == skipped {
        3
    } else if Some(id) == preferred {
        1
    } else {
        2
    }
}

fn normalize_start(bytes: &mut Vec<u8>, caps: Capabilities) -> Option<u8> {
    // Older firmware may omit both fields; a partial pair is malformed.
    if bytes.len() == 1 {
        bytes.extend_from_slice(&[caps.interaction, caps.selected_codec]);
    }
    bytes.get(2).copied()
}

fn uuids(keys: &[&str]) -> Retained<NSArray<CBUUID>> {
    // All callers use literal, well-formed Bluetooth UUIDs.
    let values: Vec<_> = keys
        .iter()
        .map(|key| unsafe { CBUUID::UUIDWithString(&NSString::from_str(key)) })
        .collect();
    NSArray::from_retained_slice(&values)
}

impl Remote {
    fn write(&self, bytes: &[u8]) -> bool {
        let Some(tx) = self.tx.as_ref() else {
            return false;
        };
        // SAFETY: tx belongs to this peripheral. CoreBluetooth silently drops
        // without-response writes when full. Wait for its readiness callback.
        unsafe {
            let flags = tx.properties();
            let mode = if flags.contains(Flags::WriteWithoutResponse)
                && self.device.canSendWriteWithoutResponse()
            {
                Write::WithoutResponse
            } else if flags.contains(Flags::Write) {
                Write::WithResponse
            } else {
                return false;
            };
            self.device
                .writeValue_forCharacteristic_type(&NSData::with_bytes(bytes), tx, mode);
        }
        true
    }

    fn try_handshake(&mut self) {
        if self.handshake.can_request() {
            self.handshake.requested = self.write(GET_CAPABILITIES_V10);
        }
    }

    fn read_power(&mut self, force: bool) {
        let Some(power) = &self.power_reader else {
            return;
        };
        self.power.pending |= force;
        // SAFETY: only a readable characteristic of this peripheral is stored.
        let notifying = unsafe { power.isNotifying() };
        if self
            .power
            .begin_read(Instant::now(), notifying, self.active_session.is_some())
        {
            unsafe { self.device.readValueForCharacteristic(power) };
        }
    }

    // Piggyback retries on discovery only while settings is requesting status.
    fn refresh_battery(&mut self, visible: bool) {
        if visible {
            self.read_power(false);
        }
        if let Some((level, last)) = &mut self.battery_reader
            && last.elapsed().as_secs() >= 300
            && !unsafe { level.isNotifying() }
        {
            *last = Instant::now();
            // SAFETY: only a readable characteristic on the current device is saved.
            unsafe { self.device.readValueForCharacteristic(level) };
        }
    }
}

#[derive(Default)]
struct PowerSync {
    value: Option<Power>,
    last_read: Option<Instant>,
    pending: bool,
}

impl PowerSync {
    fn begin_read(&mut self, now: Instant, notifying: bool, recording: bool) -> bool {
        if recording || (notifying && !self.pending && self.value.is_some()) {
            return false;
        }
        if self
            .last_read
            .is_some_and(|last| now.duration_since(last).as_secs_f64() < 1.0)
        {
            return false;
        }
        self.last_read = Some(now);
        self.pending = true;
        true
    }

    fn receive(&mut self, data: Option<&[u8]>) -> Option<Power> {
        // Keep the previous snapshot on a failed read and retry on the next
        // visible, idle discovery tick, even if notifications are enabled.
        let next = data.and_then(Power::decode)?;
        self.pending = next.charging.is_none() && next.wired != Some(true);
        (self.value.replace(next) != Some(next)).then_some(next)
    }
}

impl Bridge {
    fn control(&mut self, delegate: &InsenBluetooth, mut bytes: Vec<u8>) {
        let Some(remote) = self.remote.as_mut() else {
            return;
        };
        let Some(&opcode) = bytes.first() else { return };
        if self.phase == Phase::Discovering && opcode == 0x0B && remote.handshake.requested {
            let Some(caps) = remote.handshake.response(&bytes) else {
                return self.failed(delegate, "unsupported");
            };
            remote.caps = Some(caps);
            self.preferred = Some(remote.id.clone());
            let ready = Event::Ready {
                id: remote.id.clone(),
                name: remote.name.clone(),
                model: remote.handshake.model.map(str::to_owned),
                caps,
            };
            let battery = remote.battery;
            let power = remote.power.value;
            self.phase = Phase::Ready;
            self.attempts = 0;
            self.skipped = None;
            self.cancel_timer();
            if self.core.settings_active() {
                self.arm(delegate, REFRESH);
            }
            self.emit(ready);
            if let Some(level) = battery {
                self.emit(Event::Battery(level));
            }
            if power.is_some() {
                self.emit(Event::Power(power));
            }
            return;
        }
        let Some(caps) = remote.caps else { return };
        match opcode {
            0x08 => {
                // A lost STOP must not block the next press after the audio worker times out.
                if remote
                    .active_session
                    .is_some_and(|(_, last)| last.elapsed() < crate::session::LOST_STOP)
                {
                    return;
                }
                remote.active_session = None;
                if let Some(cmd) = (MicCommand::Open {
                    version: caps.version,
                    codec: caps.selected_codec,
                })
                .encode()
                    && !remote.write(&cmd)
                {
                    self.failed(delegate, "failed");
                }
            }
            // These remotes can begin a session without an explicit MIC_OPEN.
            0x04 => {
                let Some(codec) = normalize_start(&mut bytes, caps) else {
                    return;
                };
                if codec != caps.selected_codec {
                    return self.failed(delegate, "unsupported");
                }
                remote.active_session =
                    Some((bytes.get(3).copied().unwrap_or_default(), Instant::now()));
            }
            0x00 => {
                remote.active_session = None;
                remote.refresh_battery(self.core.settings_active());
            }
            0x0A if bytes.len() >= 7 => {}
            _ => return,
        }
        self.emit(Event::Control(bytes));
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn current(&self, central: &CBCentralManager) -> bool {
        self.central.as_deref().is_some_and(|c| ptr::eq(c, central))
    }

    fn matches(&self, device: &CBPeripheral) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| ptr::eq(&*remote.device, device))
    }

    fn cancel_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    fn arm(&mut self, delegate: &InsenBluetooth, seconds: f64) {
        self.cancel_timer();
        // SAFETY: the selector is implemented below and this timer is created,
        // observed, and invalidated on the same run loop.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                seconds,
                delegate,
                sel!(insenTimeout:),
                None,
                false,
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            self.timer = Some(timer);
        }
    }

    fn reset(&mut self, phase: Phase) {
        self.cancel_timer();
        self.phase = phase;
        let Some(central) = self.central.take() else {
            return;
        };
        // SAFETY: disconnect only the active central's own device. An explicit
        // cancel removes this app's BLE subscription, not the macOS pairing.
        unsafe {
            central.setDelegate(None);
            let powered = central.state() == CBManagerState::PoweredOn;
            if let Some(remote) = self.remote.take() {
                remote.device.setDelegate(None);
                if powered && remote.device.state() != CBPeripheralState::Disconnected {
                    if let (Some(caps), Some((session_id, _))) =
                        (remote.caps, remote.active_session)
                        && remote.device.state() == CBPeripheralState::Connected
                        && let Some(bytes) = (MicCommand::Close {
                            version: caps.version,
                            session_id,
                        })
                        .encode()
                    {
                        remote.write(&bytes);
                    }
                    central.cancelPeripheralConnection(&remote.device);
                }
            }
        }
    }

    fn restart(&mut self, delegate: &InsenBluetooth) {
        if matches!(self.phase, Phase::Stopped | Phase::Sleeping) {
            return;
        }
        self.emit(Event::State("reconnecting"));
        self.attempts = 0;
        self.begin(delegate);
    }

    fn begin(&mut self, delegate: &InsenBluetooth) {
        self.reset(Phase::Power);
        // SAFETY: nil queue dispatches callbacks asynchronously to the main
        // thread. The controller retains the delegate until after reset.
        self.central = Some(unsafe {
            CBCentralManager::initWithDelegate_queue(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(delegate)),
                None,
            )
        });
    }

    fn failed(&mut self, delegate: &InsenBluetooth, reason: &'static str) {
        self.skipped = self.remote.as_ref().map(|r| r.id.clone());
        let delay = if reason == "unsupported" {
            10.0
        } else {
            RETRIES[self.attempts.min(1)]
        };
        self.emit(Event::State("disconnected"));
        self.reset(Phase::Backoff);
        self.attempts = (self.attempts + 1).min(1);
        self.arm(delegate, delay);
    }

    fn power_changed(&mut self, delegate: &InsenBluetooth, central: &CBCentralManager) {
        if !self.current(central) {
            return;
        }
        // SAFETY: CoreBluetooth owns central and calls us on its serial queue.
        let power = unsafe { central.state() };
        if power != CBManagerState::PoweredOn {
            self.cancel_timer();
            if let Some(remote) = self.remote.take() {
                unsafe { remote.device.setDelegate(None) };
            }
            self.phase = Phase::Power;
            self.emit(Event::State(match power {
                CBManagerState::Unauthorized => "denied",
                CBManagerState::Unsupported => "unsupported",
                CBManagerState::PoweredOff => "powered_off",
                _ => "disconnected",
            }));
            return;
        }
        if self.phase != Phase::Power {
            return;
        }
        self.phase = Phase::Waiting;
        self.refresh_devices(delegate);
    }

    fn refresh_devices(&mut self, delegate: &InsenBluetooth) {
        let Some(central) = self.central.clone() else {
            return;
        };
        let connected = unsafe {
            central.retrieveConnectedPeripheralsWithServices(&uuids(&[ATVV_SERVICE_UUID]))
        };
        let mut devices = Vec::new();
        for device in connected.iter() {
            let id = unsafe { device.identifier() }.UUIDString().to_string();
            let name = unsafe { device.name() }.map(|n| n.to_string());
            let saved = self
                .preferred
                .as_deref()
                .filter(|p| p.eq_ignore_ascii_case(&id));
            if admission::accepts(saved, None, &id, None, name.as_deref()) {
                devices.push((id, name.unwrap_or_else(|| "小米蓝牙遥控器".into()), device));
            }
        }
        devices.sort_by(|a, b| a.0.cmp(&b.0));
        self.emit(Event::Devices(
            devices
                .iter()
                .map(|(id, name, _)| (id.clone(), name.clone()))
                .collect(),
        ));
        if self.phase == Phase::Ready {
            self.attempts = 0;
            self.skipped = None;
            if self.core.settings_active() {
                if let Some(remote) = self.remote.as_mut()
                    && remote.active_session.is_none()
                {
                    remote.refresh_battery(true);
                }
                self.arm(delegate, REFRESH);
            } else {
                // Idle resident core: stay event-driven with zero periodic timers
                // when the settings window is closed.
                self.cancel_timer();
            }
            return;
        }
        let target = self.target.take();
        let Some((id, name, device)) = devices.into_iter().min_by_key(|(id, _, _)| {
            priority(
                id,
                target.as_deref(),
                self.preferred.as_deref(),
                self.skipped.as_deref(),
            )
        }) else {
            self.emit(Event::State("disconnected"));
            self.arm(delegate, 3.0);
            return;
        };
        self.remote = Some(Remote {
            device: device.retain(),
            id,
            name,
            tx: None,
            audio: None,
            control: None,
            handshake: Handshake::default(),
            battery: None,
            battery_reader: None,
            power: PowerSync::default(),
            power_reader: None,
            caps: None,
            active_session: None,
        });
        self.phase = Phase::Connecting;
        self.emit(Event::State("connecting"));
        self.arm(delegate, 8.0);
        // Subscribe only to a device already connected by macOS.
        unsafe {
            central.connectPeripheral_options(&device, None);
        }
    }
}

define_class!(
    // SAFETY: NSObject has no extra superclass invariants. Nil queue and main
    // run-loop timers guarantee serial access to the ivars on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Bridge>]
    struct InsenBluetooth;

    unsafe impl NSObjectProtocol for InsenBluetooth {}

    impl InsenBluetooth {
        #[unsafe(method(insenTimeout:))]
        fn timeout(&self, timer: &NSTimer) {
            let mut state = self.ivars().borrow_mut();
            if !state.timer.as_deref().is_some_and(|t| ptr::eq(t, timer)) { return }
            state.cancel_timer();
            match state.phase {
                Phase::Backoff => state.begin(self),
                Phase::Waiting | Phase::Ready => state.refresh_devices(self),
                Phase::Connecting | Phase::Discovering => state.failed(self, "failed"),
                _ => {}
            }
        }
    }

    // SAFETY: selectors and argument types match CoreBluetooth's delegate ABI.
    unsafe impl CBCentralManagerDelegate for InsenBluetooth {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn power(&self, central: &CBCentralManager) {
            self.ivars().borrow_mut().power_changed(self, central);
        }

        #[unsafe(method(centralManager:didConnectPeripheral:))]
        fn connected(&self, central: &CBCentralManager, device: &CBPeripheral) {
            let mut state = self.ivars().borrow_mut();
            if state.phase != Phase::Connecting || !state.current(central) || !state.matches(device) { return }
            state.emit(Event::State("discovering"));
            state.phase = Phase::Discovering;
            state.arm(self, 8.0);
            unsafe {
                device.setDelegate(Some(ProtocolObject::from_ref(self)));
                device.discoverServices(Some(&uuids(&[ATVV_SERVICE_UUID, INFO, BATTERY])));
            }
        }

        #[unsafe(method(centralManager:didFailToConnectPeripheral:error:))]
        fn failed(&self, central: &CBCentralManager, device: &CBPeripheral, _error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if state.current(central) && state.matches(device) {
                state.failed(self, "failed");
            }
        }

        #[unsafe(method(centralManager:didDisconnectPeripheral:error:))]
        fn disconnected(&self, central: &CBCentralManager, device: &CBPeripheral, _error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if state.current(central) && state.matches(device) {
                state.failed(self, "disconnected");
            }
        }
    }

    unsafe impl CBPeripheralDelegate for InsenBluetooth {
        #[unsafe(method(peripheral:didDiscoverServices:))]
        fn services(&self, device: &CBPeripheral, error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if state.phase != Phase::Discovering || !state.matches(device) { return }
            let Some(services) = (unsafe { device.services() }).filter(|_| error.is_none()) else {
                return state.failed(self, "failed")
            };
            let mut voice = false;
            let mut info = false;
            for service in services.iter() {
                let characteristics = match unsafe { service.UUID().UUIDString() }.to_string().as_str() {
                    ATVV_SERVICE_UUID => {
                        voice = true;
                        uuids(&[ATVV_AUDIO_UUID, ATVV_CONTROL_UUID, ATVV_TRANSMIT_UUID])
                    },
                    INFO => {
                        info = true;
                        uuids(&[MODEL])
                    },
                    BATTERY => uuids(&[LEVEL, LEVEL_STATUS]),
                    _ => continue,
                };
                unsafe { device.discoverCharacteristics_forService(Some(&characteristics), &service); }
            }
            if !voice || !info { state.failed(self, "unsupported"); }
        }

        #[unsafe(method(peripheral:didDiscoverCharacteristicsForService:error:))]
        fn characteristics(&self, device: &CBPeripheral, service: &CBService, error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if !state.matches(device) { return }
            let service_id = unsafe { service.UUID().UUIDString() }.to_string();
            let Some(chars) = (unsafe { service.characteristics() }).filter(|_| error.is_none()) else {
                if service_id != BATTERY { state.failed(self, "failed") }
                return
            };
            let Some(remote) = state.remote.as_mut() else { return };
            let mut model_found = false;
            for ch in chars.iter() {
                // SAFETY: only use discovered characteristics of this device,
                // and only with operations allowed by their property flags.
                unsafe {
                    let id = ch.UUID().UUIDString().to_string();
                    let flags = ch.properties();
                    let notify = flags.intersects(Flags::Notify | Flags::Indicate);
                    match (service_id.as_str(), id.as_str()) {
                        (INFO, MODEL) if flags.contains(Flags::Read) => {
                            model_found = true;
                            device.readValueForCharacteristic(&ch);
                        }
                        (BATTERY, LEVEL_STATUS) => {
                            if flags.contains(Flags::Read) {
                                remote.power_reader = Some(ch.clone());
                            }
                            // Subscribe before the snapshot so plug changes cannot
                            // fall between the first read and notification setup.
                            if notify {
                                device.setNotifyValue_forCharacteristic(true, &ch);
                            } else {
                                remote.read_power(true);
                            }
                        }
                        (BATTERY, LEVEL) => {
                            if flags.contains(Flags::Read) {
                                remote.battery_reader = Some((ch.clone(), Instant::now()));
                                device.readValueForCharacteristic(&ch);
                            }
                            if notify { device.setNotifyValue_forCharacteristic(true, &ch); }
                        }
                        (ATVV_SERVICE_UUID, ATVV_TRANSMIT_UUID) if flags.intersects(Flags::Write | Flags::WriteWithoutResponse) => remote.tx = Some(ch),
                        (ATVV_SERVICE_UUID, ATVV_AUDIO_UUID) if notify => {
                            device.setNotifyValue_forCharacteristic(true, &ch);
                            remote.audio = Some(ch);
                        }
                        (ATVV_SERVICE_UUID, ATVV_CONTROL_UUID) if notify => {
                            device.setNotifyValue_forCharacteristic(true, &ch);
                            remote.control = Some(ch);
                        }
                        _ => {}
                    }
                }
            }
            if (service_id == INFO && !model_found)
                || (service_id == ATVV_SERVICE_UUID && (remote.tx.is_none() || remote.audio.is_none() || remote.control.is_none())) {
                state.failed(self, "unsupported");
            }
        }

        #[unsafe(method(peripheral:didUpdateNotificationStateForCharacteristic:error:))]
        fn subscribed(&self, device: &CBPeripheral, ch: &CBCharacteristic, error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if !state.matches(device) { return }
            let Some(remote) = state.remote.as_mut() else { return };
            let enabled = error.is_none() && unsafe { ch.isNotifying() };
            if remote.audio.as_deref().is_some_and(|audio| ptr::eq(ch, audio)) {
                remote.handshake.audio_subscribed = enabled;
            } else if remote.control.as_deref().is_some_and(|control| ptr::eq(ch, control)) {
                remote.handshake.control_subscribed = enabled;
            } else if remote.power_reader.as_deref().is_some_and(|power| ptr::eq(power, ch)) {
                // A failed subscription can still support explicit reads.
                remote.read_power(true);
                return;
            } else {
                return;
            }
            if !enabled { return state.failed(self, "failed") }
            remote.try_handshake();
        }

        #[unsafe(method(peripheralIsReadyToSendWriteWithoutResponse:))]
        fn can_send(&self, device: &CBPeripheral) {
            let mut state = self.ivars().borrow_mut();
            if state.matches(device) && let Some(remote) = state.remote.as_mut() {
                remote.try_handshake();
            }
        }

        #[unsafe(method(peripheral:didWriteValueForCharacteristic:error:))]
        fn did_write(&self, device: &CBPeripheral, _ch: &CBCharacteristic, error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if state.matches(device) && error.is_some() { state.failed(self, "failed"); }
        }

        #[unsafe(method(peripheral:didModifyServices:))]
        fn changed(&self, device: &CBPeripheral, invalid: &NSArray<CBService>) {
            let mut state = self.ivars().borrow_mut();
            if !state.matches(device) { return }
            for service in invalid.iter() {
                match unsafe { service.UUID().UUIDString() }.to_string().as_str() {
                    ATVV_SERVICE_UUID | INFO => return state.failed(self, "disconnected"),
                    BATTERY => if let Some(remote) = state.remote.as_mut() {
                        remote.battery_reader = None;
                        remote.power_reader = None;
                        remote.power = PowerSync::default();
                        state.emit(Event::Power(None));
                    },
                    _ => {}
                }
            }
        }

        #[unsafe(method(peripheral:didUpdateValueForCharacteristic:error:))]
        fn value(&self, device: &CBPeripheral, ch: &CBCharacteristic, error: Option<&NSError>) {
            let mut state = self.ivars().borrow_mut();
            if !state.matches(device) { return }
            let Some(remote) = state.remote.as_mut() else { return };
            let value = unsafe { ch.value() }.filter(|_| error.is_none()).map(|d| d.to_vec());
            if remote.audio.as_deref().is_some_and(|audio| ptr::eq(ch, audio)) {
                if remote.caps.is_some() && let Some(bytes) = value && !bytes.is_empty() {
                    if let Some((_, last)) = remote.active_session.as_mut() {
                        *last = Instant::now();
                    }
                    state.emit(Event::Audio(bytes));
                }
                return;
            }
            if remote.control.as_deref().is_some_and(|control| ptr::eq(ch, control)) {
                let Some(bytes) = value else { return state.failed(self, "failed") };
                return state.control(self, bytes);
            }
            match unsafe { ch.UUID().UUIDString() }.to_string().as_str() {
                MODEL => {
                    let Some(bytes) = value else { return state.failed(self, "failed") };
                    remote.handshake.model = std::str::from_utf8(&bytes).ok().and_then(admission::model_from_number);
                    if remote.handshake.model.is_none() { return state.failed(self, "unsupported") }
                    remote.try_handshake();
                }
                LEVEL => if let Some(&level @ 0..=100) = value.as_deref().and_then(|bytes| bytes.first()) {
                    remote.battery = Some(level);
                    if remote.caps.is_some() { state.emit(Event::Battery(level)); }
                }
                LEVEL_STATUS => {
                    if let Some(power) = remote.power.receive(value.as_deref())
                        && remote.caps.is_some()
                    {
                        state.emit(Event::Power(Some(power)));
                    }
                }
                _ => {}
            }
        }
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;

    const CAPS: &[u8] = &[0x0B, 1, 0, 3, 3, 0, 120];

    #[test]
    fn notifying_power_retries_a_missing_snapshot_then_waits_for_changes() {
        let mut sync = PowerSync::default();
        let now = Instant::now();
        let tick = std::time::Duration::from_secs_f64(REFRESH);
        assert!(sync.begin_read(now, true, false));
        assert_eq!(sync.receive(None), None);
        assert!(!sync.begin_read(now, true, false));
        assert!(sync.begin_read(now + tick, true, false));
        let charging = sync.receive(Some(&[0, 0x21, 0])).unwrap();
        assert_eq!(charging.charging, Some(true));
        assert!(!sync.begin_read(now + tick * 2, true, false));
        assert!(sync.begin_read(now + tick * 2, false, false));
    }

    #[test]
    fn reopening_while_speaking_defers_snapshot_and_read_errors_do_not_unplug() {
        let mut sync = PowerSync::default();
        let now = Instant::now();
        let tick = std::time::Duration::from_secs_f64(REFRESH);
        let charging = sync.receive(Some(&[0, 0x21, 0]));
        sync.pending = true;
        assert!(!sync.begin_read(now, true, true));
        assert!(sync.begin_read(now, true, false));
        assert_eq!(sync.receive(Some(&[0, 0x21])), None);
        assert_eq!(sync.value, charging);
        assert!(sync.begin_read(now + tick, true, false));
        assert_eq!(sync.receive(Some(&[0, 0x21, 0])), None);
        assert!(!sync.begin_read(now + tick * 2, true, false));
        let idle_wired = sync.receive(Some(&[0, 0x61, 0])).unwrap();
        assert_eq!(idle_wired.charging, Some(false));
        assert_eq!(idle_wired.wired, Some(true));
        let unplugged = sync.receive(Some(&[0, 0x41, 0])).unwrap();
        assert_eq!(unplugged.charging, Some(false));
        assert_eq!(unplugged.wired, Some(false));
    }

    #[test]
    fn delegate_registers_without_starting_a_central() {
        let _ = InsenBluetooth::class();
    }

    #[test]
    fn handshake_waits_for_both_subscriptions_and_model_once() {
        let mut handshake = Handshake::default();
        for bits in 0..8 {
            handshake.model = (bits & 1 != 0).then_some(admission::RC001);
            handshake.audio_subscribed = bits & 2 != 0;
            handshake.control_subscribed = bits & 4 != 0;
            assert_eq!(handshake.can_request(), bits == 7);
            assert!(handshake.response(CAPS).is_none());
        }
        handshake.requested = true;
        assert!(!handshake.can_request());
        assert_eq!(handshake.response(CAPS).unwrap().sample_rate, 16_000);
        assert!(handshake.response(&[0x0B, 1, 0, 1, 3, 0, 120]).is_none());
        assert!(handshake.response(&CAPS[..6]).is_none());
        assert!(handshake.response(&[0; 7]).is_none());
    }

    #[test]
    fn stream_start_uses_negotiation_only_for_a_bare_opcode() {
        let caps = Capabilities::parse(CAPS).unwrap();
        let mut legacy = vec![4];
        assert_eq!(normalize_start(&mut legacy, caps), Some(2));
        assert_eq!(legacy, [4, 3, 2]);
        assert_eq!(normalize_start(&mut vec![4, 3], caps), None);
        assert_eq!(normalize_start(&mut vec![4, 3, 1, 42], caps), Some(1));
    }

    #[test]
    fn explicit_choice_then_saved_then_other_connected_remote() {
        let choose = |target, saved, failed| {
            ["a", "b"]
                .into_iter()
                .min_by_key(|id| priority(id, target, saved, failed))
        };
        assert_eq!(choose(Some("b"), Some("a"), None), Some("b"));
        assert_eq!(choose(None, Some("b"), None), Some("b"));
        assert_eq!(choose(None, Some("a"), Some("a")), Some("b"));
        assert_eq!(choose(None, Some("gone"), None), Some("a"));
    }
}
