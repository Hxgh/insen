//! The host supplies the device time of each buffer. Readers look up that time
//! independently, so one recorder cannot consume another recorder's samples.
use crate::{DEVICE, INPUT, OUTPUT, PERIOD, RATE};
use objc2_core_audio::{
    AudioServerPlugInIOOperation as Operation, kAudioHardwareBadDeviceError,
    kAudioHardwareBadStreamError, kAudioHardwareIllegalOperationError,
    kAudioHardwareUnsupportedOperationError,
};
use objc2_core_audio_types::AudioTimeStamp;
use std::{
    ffi::c_void,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
    },
};

// AudioServerPlugInIOCycleInfo in Apple's AudioServerPlugIn.h.
#[repr(C)]
pub(crate) struct Cycle {
    counter: u64,
    nominal_frames: u32,
    current: AudioTimeStamp,
    input: AudioTimeStamp,
    output: AudioTimeStamp,
    main_ticks_per_frame: f64,
    device_ticks_per_frame: f64,
}

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

// Each cell holds the exact sample position and both Float32 bit patterns.
// Empty and in-progress cells produce silence. There is no waiting or retrying
// if a writer laps a reader during an overrun.
struct Cell {
    tag: AtomicU64,
    samples: AtomicU64,
}

impl Cell {
    const fn empty() -> Self {
        Self {
            tag: AtomicU64::new(0),
            samples: AtomicU64::new(0),
        }
    }

    fn write(&self, frame: u64, pair: [f32; 2]) {
        let bits = u64::from(pair[0].to_bits()) | (u64::from(pair[1].to_bits()) << 32);
        // HAL delivers a single mixed output. Never wait even for an overlapping
        // write from an interrupted cycle.
        if self.tag.swap(u64::MAX, AcqRel) != u64::MAX {
            self.samples.store(bits, Release);
            self.tag.store(frame + 1, Release);
        }
    }

    fn read(&self, frame: u64) -> [f32; 2] {
        if self.tag.load(Acquire) == frame + 1 {
            let bits = self.samples.load(Acquire);
            if self.tag.load(Acquire) == frame + 1 {
                return [
                    f32::from_bits(bits as u32),
                    f32::from_bits((bits >> 32) as u32),
                ];
            }
        }
        [0.0; 2]
    }
}

// Storage for 341 ms of scheduling skew, with no added playback delay.
const CAPACITY: usize = PERIOD as usize;
static RING: [Cell; CAPACITY] = [const { Cell::empty() }; CAPACITY];
static INPUT_ACTIVE: AtomicBool = AtomicBool::new(true);
static OUTPUT_ACTIVE: AtomicBool = AtomicBool::new(true);
static CLIENTS: AtomicU32 = AtomicU32::new(0);
static ANCHOR: AtomicU64 = AtomicU64::new(0);
static PERIOD_TICKS: AtomicU64 = AtomicU64::new(0);
// Only start and stop transitions are serialized. Neither the timestamp nor the
// audio callbacks take a lock, allocate memory, or invoke client HAL APIs.
static TRANSITION: Mutex<()> = Mutex::new(());

pub(crate) fn active(stream: u32) -> &'static AtomicBool {
    if stream == INPUT {
        &INPUT_ACTIVE
    } else {
        &OUTPUT_ACTIVE
    }
}

pub(crate) fn running() -> bool {
    CLIENTS.load(Acquire) > 0
}

pub(crate) fn initialize() -> i32 {
    let mut tb = Timebase { numer: 0, denom: 0 };
    if unsafe { mach_timebase_info(&mut tb) } != 0 || tb.numer == 0 || tb.denom == 0 {
        return kAudioHardwareIllegalOperationError;
    }
    let hz = 1e9 * f64::from(tb.denom) / f64::from(tb.numer);
    PERIOD_TICKS.store((hz * f64::from(PERIOD) / RATE).to_bits(), Release);
    ANCHOR.store(unsafe { mach_absolute_time() }, Release);
    0
}

pub(crate) extern "C" fn start(_: *mut c_void, device: u32, _: u32) -> i32 {
    if device != DEVICE {
        return kAudioHardwareBadDeviceError;
    }
    let _guard = TRANSITION.lock().unwrap_or_else(|e| e.into_inner());
    let clients = CLIENTS.load(Relaxed);
    if clients == u32::MAX {
        return kAudioHardwareIllegalOperationError;
    }
    if clients == 0 {
        // Touch pages before IO begins. Old samples must never become visible
        // when the new timeline starts again at zero.
        for cell in &RING {
            cell.tag.store(0, Relaxed);
            cell.samples.store(0, Relaxed);
        }
        ANCHOR.store(unsafe { mach_absolute_time() }, Release);
    }
    CLIENTS.store(clients + 1, Release);
    0
}

pub(crate) extern "C" fn stop(_: *mut c_void, device: u32, _: u32) -> i32 {
    if device != DEVICE {
        return kAudioHardwareBadDeviceError;
    }
    let _guard = TRANSITION.lock().unwrap_or_else(|e| e.into_inner());
    let clients = CLIENTS.load(Relaxed);
    if clients == 0 {
        return kAudioHardwareIllegalOperationError;
    }
    CLIENTS.store(clients - 1, Release);
    0
}

fn position(anchor: u64, now: u64, ticks: f64) -> (f64, u64) {
    let periods = (now.saturating_sub(anchor) as f64 / ticks).floor();
    let host = anchor.saturating_add((periods * ticks).round() as u64);
    (periods * f64::from(PERIOD), host)
}

pub(crate) unsafe extern "C" fn timestamp(
    _: *mut c_void,
    device: u32,
    _: u32,
    sample: *mut f64,
    host: *mut u64,
    seed: *mut u64,
) -> i32 {
    if device != DEVICE {
        return kAudioHardwareBadDeviceError;
    }
    let ticks = f64::from_bits(PERIOD_TICKS.load(Acquire));
    if ticks == 0.0 || sample.is_null() || host.is_null() || seed.is_null() {
        return kAudioHardwareIllegalOperationError;
    }
    let anchor = ANCHOR.load(Acquire);
    let (frames, time) = position(anchor, unsafe { mach_absolute_time() }, ticks);
    unsafe {
        sample.write(frames);
        host.write(time);
        seed.write(anchor);
    }
    0
}

pub(crate) unsafe extern "C" fn will_do(
    _: *mut c_void,
    device: u32,
    _: u32,
    op: u32,
    enabled: *mut u8,
    in_place: *mut u8,
) -> i32 {
    if device != DEVICE {
        return kAudioHardwareBadDeviceError;
    }
    let performs = op == Operation::ReadInput.0 || op == Operation::WriteMix.0;
    unsafe {
        if !enabled.is_null() {
            enabled.write(performs.into());
        }
        if !in_place.is_null() {
            in_place.write(1);
        }
    }
    0
}

pub(crate) extern "C" fn boundary(
    _: *mut c_void,
    device: u32,
    _: u32,
    _: u32,
    _: u32,
    _: *const Cycle,
) -> i32 {
    if device == DEVICE {
        0
    } else {
        kAudioHardwareBadDeviceError
    }
}

pub(crate) unsafe extern "C" fn process(
    _: *mut c_void,
    device: u32,
    stream: u32,
    _: u32,
    op: u32,
    count: u32,
    cycle: *const Cycle,
    main: *mut c_void,
    _: *mut c_void,
) -> i32 {
    if device != DEVICE {
        return kAudioHardwareBadDeviceError;
    }
    let Some(cycle) = (unsafe { cycle.as_ref() }) else {
        return kAudioHardwareIllegalOperationError;
    };
    if count == 0 {
        return 0;
    }
    if main.is_null() {
        return kAudioHardwareIllegalOperationError;
    }
    let reading = op == Operation::ReadInput.0;
    if !reading && op != Operation::WriteMix.0 {
        return kAudioHardwareUnsupportedOperationError;
    }
    if stream != if reading { INPUT } else { OUTPUT } {
        return kAudioHardwareBadStreamError;
    }
    let time = if reading {
        cycle.input.mSampleTime
    } else {
        cycle.output.mSampleTime
    };
    let available = running() && active(stream).load(Acquire) && time.abs() < (1u64 << 53) as f64;
    if !available {
        if reading {
            unsafe { main.cast::<[f32; 2]>().write_bytes(0, count as usize) };
        }
        return 0;
    }
    let first = time.round() as i64;
    for index in 0..count {
        let frame = first + i64::from(index);
        let cell = &RING[frame as usize % CAPACITY];
        // The host owns count interleaved stereo frames. Input memory may be
        // uninitialized, so write every frame without creating a Rust reference.
        let buffer = unsafe { main.cast::<[f32; 2]>().add(index as usize) };
        if reading {
            let samples = if frame < 0 {
                [0.0; 2]
            } else {
                cell.read(frame as u64)
            };
            unsafe { buffer.write_unaligned(samples) };
        } else if frame >= 0 {
            cell.write(frame as u64, unsafe { buffer.read_unaligned() });
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_wrap_and_repeated_reads() {
        let cell = Cell::empty();
        let now = 23;
        let later = now + CAPACITY as u64;
        let audio = [0.75, -0.25];
        assert_eq!(cell.read(now), [0.0; 2]);
        cell.write(now, audio);
        assert_eq!(cell.read(now), audio);
        assert_eq!(cell.read(now), audio);
        assert_eq!(cell.read(later), [0.0; 2]);
        cell.write(later, [1.0, -1.0]);
        assert_eq!(cell.read(now), [0.0; 2]);
        assert_eq!(cell.read(later), [1.0, -1.0]);
    }

    #[test]
    fn clock_tracks_periods_even_after_missed_callbacks() {
        let ticks = 8_192_000.0; // 24 MHz at 48 kHz
        assert_eq!(position(23, 8_192_022, ticks), (0.0, 23));
        assert_eq!(position(23, 8_192_023, ticks), (16_384.0, 8_192_023));
        assert_eq!(position(23, 24_000_023, ticks), (32_768.0, 16_384_023));
        assert_eq!(
            position(23, 86_400_000_000_023, ticks),
            (172_800_000_000.0, 86_400_000_000_023)
        );
    }
}
