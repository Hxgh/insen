//! macOS 14+ AUHAL real-time audio output to the dedicated Insen virtual microphone device.
//!
//! Target device contract:
//! - Device UID: `io.insen.microphone`
//! - Device name: `应声 Insen`
//! - Stream format: 48,000 Hz, 32-bit float (`Float32`), 2 channels interleaved
//! - Input accepted by [`Output::push`]: 16,000 Hz mono `Float32`, polyphase 3x upsampled
//! - Never falls back to physical or default output devices and never alters system volume.

use std::{
    cell::UnsafeCell,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub const DEVICE_UID: &str = "io.insen.microphone";
pub const DEVICE_NAME: &str = "应声 Insen";
#[cfg(target_os = "macos")]
pub(crate) use macos::{default_input, use_as_input};
pub const INPUT_SAMPLE_RATE: u32 = 16_000;
pub const OUTPUT_SAMPLE_RATE: u32 = 48_000;
pub const UPSAMPLE_FACTOR: usize = 3;
pub const OUTPUT_CHANNELS: u32 = 2;

/// Bounded queue duration: 500 ms at 48 kHz (24,000 stereo frames = 8,000 input samples at 16 kHz).
pub const QUEUE_DURATION_MS: usize = 500;
pub const QUEUE_CAPACITY_FRAMES: usize = OUTPUT_SAMPLE_RATE as usize * QUEUE_DURATION_MS / 1000;
const RING_BACKING_CAPACITY: usize = 32_768; // Power of 2 >= QUEUE_CAPACITY_FRAMES (24,000)
const RING_MASK: usize = RING_BACKING_CAPACITY - 1;
const _: () = assert!(
    RING_BACKING_CAPACITY.is_power_of_two() && RING_BACKING_CAPACITY >= QUEUE_CAPACITY_FRAMES
);

/// Startup prebuffer watermark: 30 ms at 48 kHz (1,440 frames = 2 ATVV 15 ms packets).
const PREBUFFER_FRAMES: usize = 1_440;
/// Maximum wait before releasing a short utterance (< 30 ms) so tail drain never deadlocks: 40 ms.
const PREBUFFER_MAX_WAIT_FRAMES: usize = 1_920;

const TAPS_PER_PHASE: usize = 21;

/// Returns `true` iff the dedicated virtual microphone output device (`io.insen.microphone`)
/// is present, alive, has a single stereo output stream, and runs at 48 kHz.
///
/// Read-only probe: does not start audio playback, mutate device state, or request permissions.
pub fn available() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::find_target_device().is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Real-time AUHAL output stream targeting the dedicated virtual microphone (`io.insen.microphone`).
///
/// Designed for single-worker-thread ownership (`push`, `drained`, `healthy`, `Drop`) feeding
/// CoreAudio's lock-free real-time render callback.
pub struct Output {
    backend: OutputBackend,
    shared: Arc<SharedState>,
    resampler: PolyphaseResampler,
}

impl Output {
    /// Opens AUHAL targeting ONLY the virtual device with UID `io.insen.microphone` and starts playback.
    ///
    /// Never falls back to default or physical audio devices and never modifies system volume.
    pub fn open() -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            let shared = Arc::new(SharedState::new());
            let backend = macos::AuHalBackend::open(&shared)?;
            Ok(Self {
                backend: OutputBackend::Macos(backend),
                shared,
                resampler: PolyphaseResampler::new(),
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err("AUHAL audio output is only supported on macOS 14+".into())
        }
    }

    /// Accepts 16 kHz mono `Float32` samples, performs 3x polyphase FIR resampling to 48 kHz
    /// stereo interleaved frames, and pushes them into the bounded lock-free queue.
    ///
    /// Returns the number of input samples accepted (up to `samples.len()`). Unaccepted tail
    /// samples are not consumed by the resampler and can be retried on a subsequent call.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        if samples.is_empty() || !self.shared.healthy.load(Ordering::Acquire) {
            return 0;
        }
        let accept = samples
            .len()
            .min(self.shared.ring.writable_frames() / UPSAMPLE_FACTOR);
        // SAFETY: Only Output::push writes to this ring. Its exclusive borrow
        // prevents overlapping producers. The consumer can only increase free space.
        unsafe {
            self.shared
                .ring
                .write(&samples[..accept], &mut self.resampler)
        };
        accept
    }

    /// Returns `true` when all queued audio frames have been consumed by the output callback.
    pub fn drained(&self) -> bool {
        self.shared.ring.readable_frames() == 0
    }

    /// Returns `true` while the target virtual device remains alive and the AUHAL unit is running
    /// without abnormal stops or render errors.
    pub fn healthy(&self) -> bool {
        if !self.shared.healthy.load(Ordering::Acquire) {
            return false;
        }
        if !self.backend.check_healthy() {
            self.shared.healthy.store(false, Ordering::Release);
            return false;
        }
        true
    }

    #[cfg(test)]
    fn open_mock(mock: Arc<MockBackendState>) -> Self {
        Self {
            backend: OutputBackend::Mock(mock),
            shared: Arc::new(SharedState::new()),
            resampler: PolyphaseResampler::new(),
        }
    }
}

enum OutputBackend {
    #[cfg(target_os = "macos")]
    Macos(macos::AuHalBackend),
    #[cfg(not(target_os = "macos"))]
    Unavailable,
    #[cfg(test)]
    Mock(Arc<MockBackendState>),
}

impl OutputBackend {
    fn check_healthy(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::Macos(hal) => hal.check_healthy(),
            #[cfg(not(target_os = "macos"))]
            Self::Unavailable => false,
            #[cfg(test)]
            Self::Mock(mock) => {
                mock.alive.load(Ordering::Acquire) && mock.running.load(Ordering::Acquire)
            }
        }
    }
}

#[cfg(test)]
struct MockBackendState {
    alive: AtomicBool,
    running: AtomicBool,
}

#[cfg(test)]
impl MockBackendState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            alive: AtomicBool::new(true),
            running: AtomicBool::new(true),
        })
    }
}

#[inline]
fn sanitize_output(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Kaiser-windowed polyphase 3x FIR interpolator (16 kHz -> 48 kHz).
///
/// Prototype filter: length L = 61 (21 taps per phase, group delay = 10 input samples = 0.625 ms),
/// Kaiser beta = 6.0, normalized cutoff fc = 0.945 of 16 kHz Nyquist (7,560 Hz).
/// Each phase branch sums to 1.0 for exact DC preservation and >63 dB image rejection above 9.2 kHz.
struct PolyphaseResampler {
    // Mirrored 2 * TAPS_PER_PHASE history so &[head..head + TAPS_PER_PHASE] is always contiguous
    // in newest-to-oldest order without element shifting or modulo indexing.
    history: [f32; TAPS_PER_PHASE * 2],
    head: usize,
}

impl PolyphaseResampler {
    fn new() -> Self {
        Self {
            history: [0.0; TAPS_PER_PHASE * 2],
            head: 0,
        }
    }

    #[inline]
    fn process_sample(&mut self, sample: f32) -> [f32; UPSAMPLE_FACTOR] {
        let x = sanitize_output(sample);
        self.head = if self.head == 0 {
            TAPS_PER_PHASE - 1
        } else {
            self.head - 1
        };
        self.history[self.head] = x;
        self.history[self.head + TAPS_PER_PHASE] = x;

        let window = &self.history[self.head..self.head + TAPS_PER_PHASE];
        [
            dot_21(window, &POLYPHASE_TAPS[0]),
            dot_21(window, &POLYPHASE_TAPS[1]),
            dot_21(window, &POLYPHASE_TAPS[2]),
        ]
    }
}

#[inline]
fn dot_21(a: &[f32], b: &[f32; TAPS_PER_PHASE]) -> f32 {
    let mut sum = 0.0f32;
    let mut i = 0;
    while i < TAPS_PER_PHASE {
        sum += a[i] * b[i];
        i += 1;
    }
    sum
}

// Precomputed 3-phase polyphase coefficients (sum of each branch == 1.0).
#[allow(clippy::excessive_precision)]
const POLYPHASE_TAPS: [[f32; TAPS_PER_PHASE]; UPSAMPLE_FACTOR] = [
    [
        -4.6762165503e-04,
        1.8913751591e-03,
        -4.6667389322e-03,
        9.1583532679e-03,
        -1.5481422194e-02,
        2.3380241308e-02,
        -3.2185454313e-02,
        4.0880325575e-02,
        -4.8274442466e-02,
        5.3247825238e-02,
        9.4503511802e-01,
        5.3247825238e-02,
        -4.8274442466e-02,
        4.0880325575e-02,
        -3.2185454313e-02,
        2.3380241308e-02,
        -1.5481422194e-02,
        9.1583532679e-03,
        -4.6667389322e-03,
        1.8913751591e-03,
        -4.6762165503e-04,
    ],
    [
        -3.3913493884e-04,
        1.4903429557e-03,
        -4.2764256324e-03,
        9.7986358593e-03,
        -1.9432418717e-02,
        3.4930717016e-02,
        -5.9009850247e-02,
        9.7731499741e-02,
        -1.7200484782e-01,
        4.3282795036e-01,
        7.9559524898e-01,
        -1.6570610790e-01,
        7.0426338927e-02,
        -3.1725091669e-02,
        1.2613661408e-02,
        -3.2416174000e-03,
        -6.9842212338e-04,
        1.7043005920e-03,
        -1.3758735436e-03,
        6.9109414611e-04,
        0.0000000000e+00,
    ],
    [
        6.9109414611e-04,
        -1.3758735436e-03,
        1.7043005920e-03,
        -6.9842212338e-04,
        -3.2416174000e-03,
        1.2613661408e-02,
        -3.1725091669e-02,
        7.0426338927e-02,
        -1.6570610790e-01,
        7.9559524898e-01,
        4.3282795036e-01,
        -1.7200484782e-01,
        9.7731499741e-02,
        -5.9009850247e-02,
        3.4930717016e-02,
        -1.9432418717e-02,
        9.7986358593e-03,
        -4.2764256324e-03,
        1.4903429557e-03,
        -3.3913493884e-04,
        0.0000000000e+00,
    ],
];

#[repr(align(64))]
struct CachePadded<T>(T);

/// Wait-free single-producer single-consumer bounded ring buffer storing 48 kHz interleaved
/// stereo `[f32; 2]` frames.
struct AudioRingBuffer {
    data: Box<[UnsafeCell<[f32; 2]>]>,
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
}

// SAFETY: `AudioRingBuffer` enforces strict SPSC ownership across disjoint ring regions,
// synchronized with Acquire/Release atomic indices.
unsafe impl Sync for AudioRingBuffer {}

impl AudioRingBuffer {
    fn new() -> Self {
        Self {
            data: (0..RING_BACKING_CAPACITY)
                .map(|_| UnsafeCell::new([0.0; 2]))
                .collect(),
            head: CachePadded(AtomicUsize::new(0)),
            tail: CachePadded(AtomicUsize::new(0)),
        }
    }

    #[inline]
    fn readable_frames(&self) -> usize {
        let tail = self.tail.0.load(Ordering::Acquire);
        let head = self.head.0.load(Ordering::Acquire);
        tail.wrapping_sub(head)
    }

    #[inline]
    fn writable_frames(&self) -> usize {
        QUEUE_CAPACITY_FRAMES.saturating_sub(self.readable_frames())
    }

    /// Caller must be the exclusive producer, with space for all upsampled frames.
    unsafe fn write(&self, samples: &[f32], resampler: &mut PolyphaseResampler) {
        let count = samples.len() * UPSAMPLE_FACTOR;
        debug_assert!(count <= self.writable_frames());
        let tail = self.tail.0.load(Ordering::Relaxed);
        let frames = samples
            .iter()
            .flat_map(|&sample| resampler.process_sample(sample));
        for (index, value) in frames.enumerate() {
            let slot = &self.data[tail.wrapping_add(index) & RING_MASK];
            // SAFETY: These slots are disjoint from [head, tail) and become
            // readable only once tail is published below.
            unsafe { slot.get().write([sanitize_output(value); 2]) };
        }
        self.tail
            .0
            .store(tail.wrapping_add(count), Ordering::Release);
    }

    /// Real-time safe consumer read. Copies up to `max_frames` into `dst`.
    #[inline]
    unsafe fn read_into_raw(&self, dst: *mut [f32; 2], max_frames: usize) -> (usize, usize) {
        let tail = self.tail.0.load(Ordering::Acquire);
        let head = self.head.0.load(Ordering::Relaxed);
        let avail = tail.wrapping_sub(head);
        let count = avail.min(max_frames);
        if count > 0 {
            let data = self.data.as_ptr().cast::<[f32; 2]>();
            let read_pos = head & RING_MASK;
            let first = count.min(RING_BACKING_CAPACITY - read_pos);
            let second = count - first;
            // SAFETY: `[read_pos..read_pos + first]` and `[0..second]` were published by the
            // producer before `tail` Release-store, and `dst` is valid for `max_frames` frames.
            unsafe {
                ptr::copy_nonoverlapping(data.add(read_pos), dst, first);
                if second > 0 {
                    ptr::copy_nonoverlapping(data, dst.add(first), second);
                }
            }
            self.head
                .0
                .store(head.wrapping_add(count), Ordering::Release);
        }
        (count, avail - count)
    }
}

struct ConsumerPlaybackState {
    playing: bool,
    wait_frames: usize,
}

struct SharedState {
    ring: AudioRingBuffer,
    consumer: UnsafeCell<ConsumerPlaybackState>,
    healthy: AtomicBool,
}

// SAFETY: `consumer` is touched exclusively by the single real-time audio consumer thread
// (serialized by CoreAudio HAL); all other fields are atomics or SPSC-safe.
unsafe impl Sync for SharedState {}

impl SharedState {
    fn new() -> Self {
        Self {
            ring: AudioRingBuffer::new(),
            consumer: UnsafeCell::new(ConsumerPlaybackState {
                playing: false,
                wait_frames: 0,
            }),
            healthy: AtomicBool::new(true),
        }
    }

    /// Real-time render consumer step: zero allocations, zero locks, zero syscalls.
    ///
    /// Returns `true` when the entire output buffer contains silence.
    ///
    /// # Safety
    /// Must only be invoked by the single consumer thread with `dst` valid for `frames` elements.
    #[inline]
    unsafe fn render_stereo_frames(&self, dst: *mut [f32; 2], frames: usize) -> bool {
        if frames == 0 {
            return true;
        }

        // SAFETY: Exclusive consumer-thread access to `self.consumer`.
        let state = unsafe { &mut *self.consumer.get() };
        let avail = self.ring.readable_frames();

        if !state.playing {
            if avail == 0 {
                state.wait_frames = 0;
                // SAFETY: `dst` is valid for `frames` `[f32; 2]` elements.
                unsafe { ptr::write_bytes(dst, 0, frames) };
                return true;
            }
            if avail >= PREBUFFER_FRAMES {
                state.playing = true;
                state.wait_frames = 0;
            } else {
                state.wait_frames = state.wait_frames.saturating_add(frames);
                if state.wait_frames >= PREBUFFER_MAX_WAIT_FRAMES {
                    // Release short utterances so tail drain completes cleanly without deadlock.
                    state.playing = true;
                    state.wait_frames = 0;
                } else {
                    // SAFETY: `dst` is valid for `frames` `[f32; 2]` elements.
                    unsafe { ptr::write_bytes(dst, 0, frames) };
                    return true;
                }
            }
        }

        // SAFETY: `dst` is valid for `frames` `[f32; 2]` elements.
        let (read_frames, remaining) = unsafe { self.ring.read_into_raw(dst, frames) };
        if read_frames < frames {
            // SAFETY: `dst.add(read_frames)` is valid for `frames - read_frames` elements.
            unsafe { ptr::write_bytes(dst.add(read_frames), 0, frames - read_frames) };
        }
        if remaining == 0 {
            // Re-arm startup prebuffer for the next utterance once the queue drains empty.
            state.playing = false;
            state.wait_frames = 0;
        }
        read_frames == 0
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{ffi::c_void, mem::size_of};

    type Unit = *mut c_void;
    type CFStringRef = *const c_void;
    pub(super) type AudioUnitRenderActionFlags = u32;

    const GLOBAL: u32 = 0;
    const INPUT: u32 = 1;
    const OUTPUT: u32 = 2;
    const STREAM_FORMAT: u32 = 8;
    const MAXIMUM_FRAMES_PER_SLICE: u32 = 14;
    const LAST_RENDER_ERROR: u32 = 22;
    const SET_RENDER_CALLBACK: u32 = 23;
    const CURRENT_DEVICE: u32 = 2000;
    const IS_RUNNING: u32 = 2001;
    const ENABLE_IO: u32 = 2003;
    pub(super) const K_AUDIO_UNIT_TYPE_OUTPUT: u32 = u32::from_be_bytes(*b"auou");
    pub(super) const K_AUDIO_UNIT_SUB_TYPE_HAL_OUTPUT: u32 = u32::from_be_bytes(*b"ahal");
    pub(super) const K_AUDIO_UNIT_MANUFACTURER_APPLE: u32 = u32::from_be_bytes(*b"appl");
    pub(super) const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
    pub(super) const K_AUDIO_FORMAT_FLAGS_NATIVE_FLOAT_PACKED: u32 = 0x9;
    pub(super) const K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE: u32 = 0x10;
    pub(super) const K_AUDIO_UNIT_ERR_INVALID_PARAMETER: i32 = -10878;

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioObjectPropertyAddress {
        pub(super) m_selector: u32,
        pub(super) m_scope: u32,
        pub(super) m_element: u32,
    }

    #[cfg(test)]
    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioValueRange {
        pub(super) m_minimum: f64,
        pub(super) m_maximum: f64,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioStreamBasicDescription {
        pub(super) m_sample_rate: f64,
        pub(super) m_format_id: u32,
        pub(super) m_format_flags: u32,
        pub(super) m_bytes_per_packet: u32,
        pub(super) m_frames_per_packet: u32,
        pub(super) m_bytes_per_frame: u32,
        pub(super) m_channels_per_frame: u32,
        pub(super) m_bits_per_channel: u32,
        pub(super) m_reserved: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioBuffer {
        pub(super) m_number_channels: u32,
        pub(super) m_data_byte_size: u32,
        pub(super) m_data: *mut c_void,
    }

    #[repr(C)]
    #[derive(Default)]
    pub(super) struct AudioBufferList {
        pub(super) m_number_buffers: u32,
        pub(super) m_buffers: [AudioBuffer; 1],
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioComponentDescription {
        pub(super) component_type: u32,
        pub(super) component_sub_type: u32,
        pub(super) component_manufacturer: u32,
        pub(super) component_flags: u32,
        pub(super) component_flags_mask: u32,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct SMPTETime {
        pub(super) m_subframes: i16,
        pub(super) m_subframe_divisor: i16,
        pub(super) m_counter: u32,
        pub(super) m_type: u32,
        pub(super) m_flags: u32,
        pub(super) m_hours: i16,
        pub(super) m_minutes: i16,
        pub(super) m_seconds: i16,
        pub(super) m_frames: i16,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy, PartialEq)]
    pub(super) struct AudioTimeStamp {
        pub(super) m_sample_time: f64,
        pub(super) m_host_time: u64,
        pub(super) m_rate_scalar: f64,
        pub(super) m_word_clock_time: u64,
        pub(super) m_smpte_time: SMPTETime,
        pub(super) m_flags: u32,
        pub(super) m_reserved: u32,
    }

    pub(super) type AURenderCallback = Option<
        unsafe extern "C" fn(
            in_ref_con: *mut c_void,
            io_action_flags: *mut AudioUnitRenderActionFlags,
            in_time_stamp: *const AudioTimeStamp,
            in_bus_number: u32,
            in_number_frames: u32,
            io_data: *mut AudioBufferList,
        ) -> i32,
    >;

    #[repr(C)]
    pub(super) struct AURenderCallbackStruct {
        pub(super) input_proc: AURenderCallback,
        pub(super) input_proc_ref_con: *mut c_void,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: *const c_void,
            bytes: *const u8,
            count: isize,
            encoding: u32,
            external: u8,
        ) -> CFStringRef;
        fn CFRelease(value: CFStringRef);
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectSetPropertyData(
            object: u32,
            address: *const AudioObjectPropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: u32,
            data: *const c_void,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const AudioObjectPropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
    }

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioComponentFindNext(after: Unit, desc: *const AudioComponentDescription) -> Unit;
        fn AudioComponentInstanceNew(component: Unit, instance: *mut Unit) -> i32;
        fn AudioComponentInstanceDispose(unit: Unit) -> i32;
        fn AudioUnitInitialize(unit: Unit) -> i32;
        fn AudioUnitUninitialize(unit: Unit) -> i32;
        fn AudioUnitSetProperty(
            unit: Unit,
            id: u32,
            scope: u32,
            element: u32,
            data: *const c_void,
            size: u32,
        ) -> i32;
        fn AudioUnitGetProperty(
            unit: Unit,
            id: u32,
            scope: u32,
            element: u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn AudioOutputUnitStart(unit: Unit) -> i32;
        fn AudioOutputUnitStop(unit: Unit) -> i32;
    }

    fn check(status: i32, step: &str) -> Result<(), String> {
        if status == 0 {
            Ok(())
        } else {
            Err(format!("{step}: OSStatus {status}"))
        }
    }

    // All properties read here are fixed-size POD. Insen exposes exactly one
    // interleaved output stream. Reject differently sized lists without walking
    // the flexible array at the end of AudioBufferList.
    fn property<T: Default>(
        device: u32,
        selector: &[u8; 4],
        scope: &[u8; 4],
        uid: Option<&CFStringRef>,
    ) -> Option<T> {
        let address = AudioObjectPropertyAddress {
            m_selector: u32::from_be_bytes(*selector),
            m_scope: u32::from_be_bytes(*scope),
            m_element: 0,
        };
        let mut value = T::default();
        let mut size = size_of::<T>() as u32;
        let (len, qualifier) = uid.map_or((0, ptr::null()), |id| {
            (size_of::<CFStringRef>() as u32, ptr::from_ref(id).cast())
        });
        let status = unsafe {
            AudioObjectGetPropertyData(
                device,
                &address,
                len,
                qualifier,
                &mut size,
                ptr::from_mut(&mut value).cast(),
            )
        };
        (status == 0 && size as usize == size_of::<T>()).then_some(value)
    }

    fn is_alive(id: u32) -> bool {
        property::<u32>(id, b"livn", b"glob", None) == Some(1)
    }

    fn matches_target(
        id: u32,
        transport: Option<u32>,
        rate: Option<f64>,
        layout: Option<AudioBufferList>,
    ) -> bool {
        id != 0
            && transport == Some(u32::from_be_bytes(*b"virt"))
            && rate == Some(f64::from(OUTPUT_SAMPLE_RATE))
            && layout.is_some_and(|list| {
                list.m_number_buffers == 1 && list.m_buffers[0].m_number_channels == OUTPUT_CHANNELS
            })
    }

    pub(super) fn find_target_device() -> Result<u32, String> {
        // kAudioHardwarePropertyTranslateUIDToDevice takes a pointer to CFStringRef
        // as its qualifier and returns kAudioObjectUnknown when absent.
        let uid = unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                DEVICE_UID.as_ptr(),
                DEVICE_UID.len() as isize,
                0x0800_0100,
                0,
            )
        };
        if uid.is_null() {
            return Err("无法构造设备标识".into());
        }
        let id = property::<u32>(1, b"uidd", b"glob", Some(&uid)).unwrap_or(0);
        unsafe { CFRelease(uid) };
        if id == 0
            || !is_alive(id)
            || !matches_target(
                id,
                property(id, b"tran", b"glob", None),
                property(id, b"nsrt", b"glob", None),
                property(id, b"slay", b"outp", None),
            )
        {
            return Err(format!("{DEVICE_NAME} 未就绪"));
        }
        Ok(id)
    }

    pub(crate) fn default_input() -> Option<bool> {
        let id = find_target_device().ok()?;
        Some(property::<u32>(1, b"dIn ", b"glob", None) == Some(id))
    }

    // Only the explicit settings action may change the default input.
    pub(crate) fn use_as_input() -> Result<(), String> {
        let id = find_target_device()?;
        let address = AudioObjectPropertyAddress {
            m_selector: u32::from_be_bytes(*b"dIn "),
            m_scope: u32::from_be_bytes(*b"glob"),
            m_element: 0,
        };
        // SAFETY: the system object's default input takes one AudioDeviceID.
        check(
            unsafe {
                AudioObjectSetPropertyData(
                    1,
                    &address,
                    0,
                    ptr::null(),
                    size_of::<u32>() as u32,
                    ptr::from_ref(&id).cast(),
                )
            },
            "设置系统输入",
        )
    }

    pub(super) struct AuHalBackend {
        unit: Unit,
        device: u32,
        initialized: bool,
        started: bool,
        shared: Arc<SharedState>,
    }

    // SAFETY: One producer owns the AUHAL; CoreAudio runs a single serialized render callback.
    unsafe impl Send for AuHalBackend {}

    impl AuHalBackend {
        fn set<T>(&self, id: u32, scope: u32, bus: u32, value: &T) -> Result<(), String> {
            let status = unsafe {
                AudioUnitSetProperty(
                    self.unit,
                    id,
                    scope,
                    bus,
                    ptr::from_ref(value).cast(),
                    size_of::<T>() as u32,
                )
            };
            if status == 0 {
                Ok(())
            } else {
                Err(format!("AudioUnitSetProperty({id}): OSStatus {status}"))
            }
        }

        fn get<T: Default>(&self, id: u32, scope: u32) -> Option<T> {
            let mut value = T::default();
            let mut size = size_of::<T>() as u32;
            let status = unsafe {
                AudioUnitGetProperty(
                    self.unit,
                    id,
                    scope,
                    0,
                    ptr::from_mut(&mut value).cast(),
                    &mut size,
                )
            };
            (status == 0 && size as usize == size_of::<T>()).then_some(value)
        }

        pub(super) fn open(shared: &Arc<SharedState>) -> Result<Self, String> {
            let device = find_target_device()?;
            let desc = AudioComponentDescription {
                component_type: K_AUDIO_UNIT_TYPE_OUTPUT,
                component_sub_type: K_AUDIO_UNIT_SUB_TYPE_HAL_OUTPUT,
                component_manufacturer: K_AUDIO_UNIT_MANUFACTURER_APPLE,
                ..Default::default()
            };
            let component = unsafe { AudioComponentFindNext(ptr::null_mut(), &desc) };
            if component.is_null() {
                return Err("无法定位 AUHAL".into());
            }
            let mut unit = ptr::null_mut();
            check(
                unsafe { AudioComponentInstanceNew(component, &mut unit) },
                "AudioComponentInstanceNew",
            )?;
            if unit.is_null() {
                return Err("无法创建 AUHAL".into());
            }
            let mut hal = Self {
                unit,
                device,
                initialized: false,
                started: false,
                shared: shared.clone(),
            };
            hal.set(ENABLE_IO, INPUT, 1, &0u32)?;
            hal.set(ENABLE_IO, OUTPUT, 0, &1u32)?;
            hal.set(CURRENT_DEVICE, GLOBAL, 0, &device)?;
            let frames = property::<u32>(device, b"fsiz", b"glob", None)
                .unwrap_or(0)
                .max(4096);
            hal.set(MAXIMUM_FRAMES_PER_SLICE, GLOBAL, 0, &frames)?;
            let stream = AudioStreamBasicDescription {
                m_sample_rate: f64::from(OUTPUT_SAMPLE_RATE),
                m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
                m_format_flags: K_AUDIO_FORMAT_FLAGS_NATIVE_FLOAT_PACKED,
                m_bytes_per_packet: 8,
                m_frames_per_packet: 1,
                m_bytes_per_frame: 8,
                m_channels_per_frame: OUTPUT_CHANNELS,
                m_bits_per_channel: 32,
                m_reserved: 0,
            };
            hal.set(STREAM_FORMAT, INPUT, 0, &stream)?;
            hal.set(
                SET_RENDER_CALLBACK,
                INPUT,
                0,
                &AURenderCallbackStruct {
                    input_proc: Some(render_callback),
                    input_proc_ref_con: Arc::as_ptr(shared).cast_mut().cast(),
                },
            )?;
            check(unsafe { AudioUnitInitialize(unit) }, "AudioUnitInitialize")?;
            hal.initialized = true;
            if hal.get(CURRENT_DEVICE, GLOBAL) != Some(device)
                || hal.get(STREAM_FORMAT, INPUT) != Some(stream)
                || find_target_device()? != device
            {
                return Err("AUHAL 设备或格式不匹配".into());
            }
            check(
                unsafe { AudioOutputUnitStart(unit) },
                "AudioOutputUnitStart",
            )?;
            hal.started = true;
            Ok(hal)
        }

        // Queried only by the producer, never by the audio thread. No asynchronous
        // property listeners can outlive the callback context.
        pub(super) fn check_healthy(&self) -> bool {
            is_alive(self.device)
                && self.get(CURRENT_DEVICE, GLOBAL) == Some(self.device)
                && self.get::<u32>(IS_RUNNING, GLOBAL) == Some(1)
                && self.get::<i32>(LAST_RENDER_ERROR, GLOBAL) == Some(0)
        }
    }

    impl Drop for AuHalBackend {
        fn drop(&mut self) {
            self.shared.healthy.store(false, Ordering::Release);
            // Stop the render thread before releasing its context. If CoreAudio
            // cannot dispose the unit, keep the context alive for late callbacks.
            unsafe {
                if self.started {
                    AudioOutputUnitStop(self.unit);
                }
                if self.initialized {
                    AudioUnitUninitialize(self.unit);
                }
                if AudioComponentInstanceDispose(self.unit) != 0 {
                    std::mem::forget(self.shared.clone());
                }
            }
        }
    }

    /// Called by AUHAL on a single audio thread. No allocation, blocking or OS calls.
    pub(super) unsafe extern "C" fn render_callback(
        context: *mut c_void,
        flags: *mut u32,
        _time: *const AudioTimeStamp,
        _bus: u32,
        frames: u32,
        data: *mut AudioBufferList,
    ) -> i32 {
        if context.is_null() {
            return K_AUDIO_UNIT_ERR_INVALID_PARAMETER;
        }
        let shared = unsafe { &*context.cast::<SharedState>() };
        let silence_bit = K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE;
        if !flags.is_null() {
            unsafe { *flags |= silence_bit };
        }
        if data.is_null() {
            shared.healthy.store(false, Ordering::Release);
            return K_AUDIO_UNIT_ERR_INVALID_PARAMETER;
        }
        // Build the slice from the list's raw pointer, not a borrow limited to
        // m_buffers[1]. CoreAudio owns the trailing variable-length storage.
        let buffers = unsafe {
            std::slice::from_raw_parts_mut(
                (&raw mut (*data).m_buffers).cast::<AudioBuffer>(),
                (*data).m_number_buffers as usize,
            )
        };
        let bytes = frames as usize * size_of::<[f32; 2]>();
        if let [buf] = buffers
            && buf.m_number_channels == OUTPUT_CHANNELS
            && !buf.m_data.is_null()
            && buf.m_data.cast::<[f32; 2]>().is_aligned()
            && bytes <= buf.m_data_byte_size as usize
            && shared.healthy.load(Ordering::Acquire)
        {
            let silent = unsafe { shared.render_stereo_frames(buf.m_data.cast(), frames as usize) };
            buf.m_data_byte_size = bytes as u32;
            if !silent && !flags.is_null() {
                unsafe { *flags &= !silence_bit };
            }
            return 0;
        }

        for buf in buffers {
            if !buf.m_data.is_null() {
                unsafe {
                    ptr::write_bytes(buf.m_data.cast::<u8>(), 0, buf.m_data_byte_size as usize)
                };
            }
        }
        shared.healthy.store(false, Ordering::Release);
        K_AUDIO_UNIT_ERR_INVALID_PARAMETER
    }

    #[cfg(test)]
    #[test]
    fn requires_insen_virtual_stereo_layout() {
        let accepts = |id, transport, rate, channels| {
            let mut list = AudioBufferList {
                m_number_buffers: 1,
                ..Default::default()
            };
            list.m_buffers[0].m_number_channels = channels;
            matches_target(
                id,
                Some(u32::from_be_bytes(transport)),
                Some(rate),
                Some(list),
            )
        };
        assert!(accepts(42, *b"virt", 48000., 2));
        assert!(!accepts(0, *b"virt", 48000., 2));
        assert!(!accepts(42, *b"usb ", 48000., 2));
        assert!(!accepts(42, *b"virt", 44100., 2));
        assert!(!accepts(42, *b"virt", 48000., 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use std::thread;

    fn assert_send<T: Send>() {}

    fn drain_chunk(out: &Output, frames: usize) -> (Vec<[f32; 2]>, bool) {
        let mut buf = vec![[1.234f32; 2]; frames];
        // SAFETY: `buf` is valid for `frames` `[f32; 2]` elements, single consumer in test.
        let is_silence = unsafe { out.shared.render_stereo_frames(buf.as_mut_ptr(), frames) };
        (buf, is_silence)
    }

    #[test]
    fn output_type_is_send_and_constants_consistent() {
        assert_send::<Output>();
        assert_eq!(DEVICE_UID, "io.insen.microphone");
        assert_eq!(DEVICE_NAME, "应声 Insen");
        assert_eq!(INPUT_SAMPLE_RATE, 16_000);
        assert_eq!(OUTPUT_SAMPLE_RATE, 48_000);
        assert_eq!(UPSAMPLE_FACTOR, 3);
        assert_eq!(OUTPUT_CHANNELS, 2);
        assert_eq!(QUEUE_CAPACITY_FRAMES, 24_000);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ffi_struct_layouts_match_macos_abi() {
        use macos::*;
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(size_of::<AudioObjectPropertyAddress>(), 12);
        assert_eq!(align_of::<AudioObjectPropertyAddress>(), 4);
        assert_eq!(size_of::<AudioStreamBasicDescription>(), 40);
        assert_eq!(align_of::<AudioStreamBasicDescription>(), 8);
        assert_eq!(size_of::<AudioBuffer>(), 16);
        assert_eq!(align_of::<AudioBuffer>(), 8);
        assert_eq!(size_of::<AudioBufferList>(), 24);
        assert_eq!(align_of::<AudioBufferList>(), 8);
        assert_eq!(offset_of!(AudioBufferList, m_buffers), 8);
        assert_eq!(size_of::<AudioTimeStamp>(), 64);
        assert_eq!(size_of::<AudioComponentDescription>(), 20);
        assert_eq!(align_of::<AudioComponentDescription>(), 4);
        assert_eq!(size_of::<AURenderCallbackStruct>(), 16);
        assert_eq!(align_of::<AURenderCallbackStruct>(), 8);
        assert_eq!(size_of::<AudioValueRange>(), 16);

        assert_eq!(K_AUDIO_UNIT_TYPE_OUTPUT, 0x6175_6f75);
        assert_eq!(K_AUDIO_UNIT_SUB_TYPE_HAL_OUTPUT, 0x6168_616c);
        assert_eq!(K_AUDIO_UNIT_MANUFACTURER_APPLE, 0x6170_706c);
        assert_eq!(K_AUDIO_FORMAT_LINEAR_PCM, 0x6c70_636d);
        assert_eq!(K_AUDIO_FORMAT_FLAGS_NATIVE_FLOAT_PACKED, 0x9);
    }

    #[test]
    fn resampler_preserves_dc_silence_and_sanitizes_nonfinite() {
        let mut r = PolyphaseResampler::new();
        for _ in 0..32 {
            assert_eq!(r.process_sample(0.0), [0.0, 0.0, 0.0]);
        }

        for _ in 0..40 {
            let _ = r.process_sample(0.5);
        }
        let steady = r.process_sample(0.5);
        for v in steady {
            assert!((v - 0.5).abs() < 1e-6, "DC gain drifted: {v}");
        }

        let mut r2 = PolyphaseResampler::new();
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2.5, -2.5];
        for s in bad {
            for out in r2.process_sample(s) {
                assert!(out.is_finite());
                assert!((-1.0..=1.0).contains(&out));
            }
        }
    }

    #[test]
    fn resampler_sine_snr_and_imaging_suppression() {
        for freq in [1_000.0f32, 3_000.0f32] {
            let mut r = PolyphaseResampler::new();
            let mut out = Vec::with_capacity(1600 * 3);
            for n in 0..1600 {
                let x = (TAU * freq * (n as f32) / 16_000.0).sin();
                out.extend_from_slice(&r.process_sample(x));
            }

            let delay_in = ((TAPS_PER_PHASE - 1) / 2) as f64; // 10 input samples
            let mut err2 = 0.0f64;
            let mut sig2 = 0.0f64;
            for (m, &y) in out.iter().enumerate().take(out.len() - 90).skip(90) {
                let t_in = (m as f64) / 3.0 - delay_in;
                let expected = (f64::from(TAU) * f64::from(freq) * t_in / 16_000.0).sin();
                let diff = f64::from(y) - expected;
                err2 += diff * diff;
                sig2 += expected * expected;
            }
            let snr_db = 10.0 * (sig2 / err2).log10();
            assert!(snr_db > 65.0, "SNR at {freq} Hz too low: {snr_db:.2} dB");
        }

        // Check anti-imaging stopband at 13 kHz and 19 kHz for a 3 kHz input tone.
        let mut r = PolyphaseResampler::new();
        let n_in = 1600;
        let mut out = Vec::with_capacity(n_in * 3);
        for n in 0..n_in {
            let x = (TAU * 3_000.0 * (n as f32) / 16_000.0).sin();
            out.extend_from_slice(&r.process_sample(x));
        }
        let steady = &out[120..120 + 480 * 8];
        let mag_at = |f_hz: f64| -> f64 {
            let mut re = 0.0f64;
            let mut im = 0.0f64;
            let w = f64::from(TAU) * f_hz / 48_000.0;
            for (i, &s) in steady.iter().enumerate() {
                re += f64::from(s) * (w * i as f64).cos();
                im -= f64::from(s) * (w * i as f64).sin();
            }
            (re * re + im * im).sqrt() / steady.len() as f64
        };
        let fund = mag_at(3_000.0);
        let img13 = mag_at(13_000.0);
        let img19 = mag_at(19_000.0);
        let rej13 = 20.0 * (fund / img13.max(1e-12)).log10();
        let rej19 = 20.0 * (fund / img19.max(1e-12)).log10();
        assert!(
            rej13 > 55.0,
            "13 kHz image rejection too weak: {rej13:.1} dB"
        );
        assert!(
            rej19 > 55.0,
            "19 kHz image rejection too weak: {rej19:.1} dB"
        );
    }

    #[test]
    fn resampler_chunk_boundaries_are_seamless() {
        let input: Vec<f32> = (0..300)
            .map(|i| 0.7 * (TAU * 900.0 * i as f32 / 16_000.0).sin())
            .collect();

        let mut r_one = PolyphaseResampler::new();
        let mut expected = Vec::new();
        for &s in &input {
            expected.extend_from_slice(&r_one.process_sample(s));
        }

        let mut r_chunked = PolyphaseResampler::new();
        let mut actual = Vec::new();
        for chunk in [
            &input[..17],
            &input[17..120],
            &input[120..241],
            &input[241..],
        ] {
            for &s in chunk {
                actual.extend_from_slice(&r_chunked.process_sample(s));
            }
        }
        assert_eq!(expected, actual);
    }

    #[test]
    fn bounded_queue_limits_push_and_preserves_wraparound_order() {
        let mock = MockBackendState::new();
        let mut out = Output::open_mock(mock);

        // Capacity is 24,000 stereo frames = 8,000 16 kHz input samples (500 ms).
        let big: Vec<f32> = (0..10_000).map(|i| (i as f32) * 0.00005).collect();
        let accepted = out.push(&big);
        assert_eq!(accepted, 8_000);
        assert_eq!(out.push(&big[accepted..]), 0);
        assert!(!out.drained());

        // Drain 4,096 frames (8 callbacks of 512 frames) to advance head and force wraparound later.
        let mut captured = Vec::new();
        for _ in 0..8 {
            let (chunk, is_silence) = drain_chunk(&out, 512);
            assert!(!is_silence);
            captured.extend(chunk);
        }
        assert_eq!(captured.len(), 4_096);
        for pair in &captured {
            assert_eq!(pair[0], pair[1], "stereo channels must stay identical");
        }

        // Push more samples across the ring wraparound boundary (32,768).
        let more = vec![0.25f32; 1_365];
        assert_eq!(out.push(&more), 1_365);

        // Drain everything and ensure it drains cleanly.
        let mut total_audio_frames = 4_096usize;
        for _ in 0..100 {
            if out.drained() {
                break;
            }
            let (chunk, _) = drain_chunk(&out, 512);
            // Count frames while draining; last chunk has trailing zeros.
            total_audio_frames += chunk.len();
        }
        assert!(out.drained());
        assert!(total_audio_frames >= (8_000 + 1_365) * 3);
    }

    #[test]
    fn ring_wraparound_non_multiple_of_three_preserves_exact_samples() {
        let mock = MockBackendState::new();
        let mut out = Output::open_mock(mock);

        let mut expected_resampler = PolyphaseResampler::new();
        let mut all_expected = Vec::<[f32; 2]>::new();

        // Advance tail close to RING_BACKING_CAPACITY (32,768) leaving a non-multiple-of-3 tail gap:
        // 10,835 input samples = 32,505 output frames => 263 frames left before wraparound!
        for batch_start in (0..10_835usize).step_by(2_000) {
            let batch_end = (batch_start + 2_000).min(10_835);
            let chunk: Vec<f32> = (batch_start..batch_end)
                .map(|i| (TAU * 440.0 * i as f32 / 16_000.0).sin() * 0.4)
                .collect();
            for &s in &chunk {
                for v in expected_resampler.process_sample(s) {
                    let c = sanitize_output(v);
                    all_expected.push([c, c]);
                }
            }
            assert_eq!(out.push(&chunk), chunk.len());
            while out.shared.ring.readable_frames() >= 512 {
                let (got, _) = drain_chunk(&out, 512);
                let expected_slice = &all_expected[..got.len()];
                assert_eq!(got.as_slice(), expected_slice);
                all_expected.drain(..got.len());
            }
        }

        // Push 500 input samples (1,500 output frames), spanning index 32,505..34,005 -> wraps across 32,768!
        let cross: Vec<f32> = (10_835..11_335)
            .map(|i| (TAU * 440.0 * i as f32 / 16_000.0).sin() * 0.4)
            .collect();
        for &s in &cross {
            for v in expected_resampler.process_sample(s) {
                let c = sanitize_output(v);
                all_expected.push([c, c]);
            }
        }
        assert_eq!(out.push(&cross), cross.len());

        let mut drained_frames = Vec::new();
        for _ in 0..20 {
            if out.drained() {
                break;
            }
            let (got, is_silence) = drain_chunk(&out, 512);
            if !is_silence {
                drained_frames.extend(got);
            }
        }
        assert!(out.drained());
        assert_eq!(
            &drained_frames[..all_expected.len()],
            all_expected.as_slice()
        );
        assert!(
            drained_frames[all_expected.len()..]
                .iter()
                .all(|&f| f == [0.0, 0.0])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn render_callback_offline_abi_and_silence_flag() {
        use macos::*;
        use std::ffi::c_void;
        use std::mem::size_of;

        let mock = MockBackendState::new();
        let mut out = Output::open_mock(mock);
        let state_ptr = Arc::as_ptr(&out.shared).cast::<c_void>().cast_mut();
        let ts = AudioTimeStamp::default();

        // 1. Empty queue sets OutputIsSilence and zeroes buffer.
        let mut pcm = vec![[0.99f32; 2]; 256];
        let mut flags: AudioUnitRenderActionFlags = 0;
        let mut abl = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: 2,
                m_data_byte_size: (pcm.len() * size_of::<[f32; 2]>()) as u32,
                m_data: pcm.as_mut_ptr().cast::<c_void>(),
            }],
        };
        let status = unsafe { render_callback(state_ptr, &mut flags, &ts, 0, 256, &mut abl) };
        assert_eq!(status, 0);
        assert_ne!(flags & K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE, 0);
        assert!(pcm.iter().all(|&f| f == [0.0, 0.0]));

        // 2. Primed queue outputs stereo interleaved samples without OutputIsSilence.
        let samples: Vec<f32> = (0..500)
            .map(|i| (TAU * 600.0 * i as f32 / 16_000.0).sin() * 0.5)
            .collect();
        assert_eq!(out.push(&samples), 500);
        // Reuse flags from the previous silent callback.
        let status = unsafe { render_callback(state_ptr, &mut flags, &ts, 0, 256, &mut abl) };
        assert_eq!(status, 0);
        assert_eq!(flags & K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE, 0);
        assert!(pcm.iter().any(|&f| f[0].abs() > 0.01 && f[0] == f[1]));

        // 3. Invalid channel count marks unhealthy, zeroes buffer, and returns error without panic.
        abl.m_buffers[0].m_number_channels = 1;
        flags = 0;
        let status = unsafe { render_callback(state_ptr, &mut flags, &ts, 0, 256, &mut abl) };
        assert_eq!(status, K_AUDIO_UNIT_ERR_INVALID_PARAMETER);
        assert_ne!(flags & K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE, 0);
        assert!(pcm.iter().all(|&f| f == [0.0, 0.0]));
        assert!(!out.healthy());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fragmented_atvv_speech_reaches_auhal_and_drains_after_release() {
        use crate::{protocol::Capabilities, session::VoiceSession};
        use macos::*;
        use std::time::Instant;

        let now = Instant::now();
        let caps = Capabilities::parse(&[0x0b, 1, 0, 3, 3, 0, 120]).unwrap();
        assert_eq!(caps.sample_rate, INPUT_SAMPLE_RATE);
        let mut voice = VoiceSession::default();
        let mut out = Output::open_mock(MockBackendState::new());
        voice.ready(caps);
        voice.control(&[4, 3, 2, 1], now);
        assert!(voice.audio(&[0x77; 12], now, 100).is_empty());

        // SYNC drops the partial frame. Predictor 0x4000, index 0 and zero
        // nibbles produce a known 0.5 signal across two 15 ms frames.
        voice.control(&[10, 0, 0, 0, 0x40, 0, 0], now);
        assert!(voice.audio(&[0; 37], now, 100).is_empty());
        for fragment in [&[0; 140][..], &[0; 63]] {
            let mono = voice.audio(fragment, now, 100);
            assert_eq!(mono, [0.5; 240]);
            assert_eq!(out.push(&mono), 240);
        }
        assert_eq!(out.shared.ring.readable_frames(), 1440);
        voice.control(&[0], now);
        assert!(!voice.active());
        assert!(voice.audio(&[0x77; 120], now, 100).is_empty());
        assert_eq!(out.push(&[0.; TAPS_PER_PHASE]), TAPS_PER_PHASE);

        let mut pcm = [[1.0f32; 2]; 2048];
        let context = Arc::as_ptr(&out.shared).cast_mut().cast();
        let mut flags = 0;
        for (index, chunk) in pcm.chunks_exact_mut(512).enumerate() {
            let mut data = AudioBufferList {
                m_number_buffers: 1,
                m_buffers: [AudioBuffer {
                    m_number_channels: 2,
                    m_data_byte_size: size_of_val(chunk) as u32,
                    m_data: chunk.as_mut_ptr().cast(),
                }],
            };
            // SAFETY: The mock owns the queue and this thread is its only reader.
            let status =
                unsafe { render_callback(context, &mut flags, ptr::null(), 0, 512, &mut data) };
            assert_eq!(status, 0);
            assert_eq!(
                flags & K_AUDIO_UNIT_RENDER_ACTION_OUTPUT_IS_SILENCE != 0,
                index == 3
            );
        }
        assert!(pcm.iter().all(|[left, right]| left == right));
        assert!(pcm[63..1440].iter().all(|s| (s[0] - 0.5).abs() < 1e-6));
        assert!(pcm[1440..1503].iter().any(|s| s[0] > 0.4));
        assert!(pcm[1503..].iter().all(|s| *s == [0.; 2]));
        assert!(out.drained());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn short_render_buffer_fails_without_consuming_audio_or_touching_canary() {
        use macos::*;
        let mut out = Output::open_mock(MockBackendState::new());
        assert_eq!(out.push(&[0.5; 480]), 480);
        let mut pcm = [[1.0f32; 2]; 2];
        let mut flags = 0;
        let mut abl = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: 2,
                m_data_byte_size: 8,
                m_data: pcm.as_mut_ptr().cast(),
            }],
        };
        let shared = Arc::as_ptr(&out.shared).cast_mut().cast();
        let status = unsafe { render_callback(shared, &mut flags, ptr::null(), 0, 2, &mut abl) };
        assert_eq!(status, K_AUDIO_UNIT_ERR_INVALID_PARAMETER);
        assert_eq!(pcm, [[0.0; 2], [1.0; 2]]);
        assert_eq!(out.shared.ring.readable_frames(), 1440);
        assert!(!out.healthy());
    }

    #[test]
    fn prebuffer_watermark_and_short_utterance_drain_without_deadlock() {
        let mock = MockBackendState::new();
        let mut out = Output::open_mock(mock);
        assert!(out.drained());

        // Push 1 ATVV frame (240 samples = 15 ms = 720 output frames < 1440 prebuffer watermark).
        let one_frame: Vec<f32> = (0..240)
            .map(|i| (TAU * 500.0 * i as f32 / 16_000.0).sin() * 0.6)
            .collect();
        assert_eq!(out.push(&one_frame), 240);
        assert!(!out.drained());

        // First 3 callbacks (3 * 512 = 1536 < 1920 max wait) hold for jitter margin and output silence.
        for _ in 0..3 {
            let (buf, is_silence) = drain_chunk(&out, 512);
            assert!(is_silence);
            assert!(buf.iter().all(|&f| f == [0.0, 0.0]));
            assert!(!out.drained());
        }

        // 4th callback crosses 1920 frames (40 ms) and releases the short utterance for playback!
        let (first_audio, is_silence) = drain_chunk(&out, 512);
        assert!(!is_silence);
        assert!(first_audio.iter().any(|&f| f[0].abs() > 0.01));
        assert!(!out.drained());

        // 5th callback plays remaining 208 frames and zero-fills the trailing 304 frames.
        let (tail_audio, is_silence) = drain_chunk(&out, 512);
        assert!(!is_silence);
        assert!(tail_audio[..208].iter().any(|&f| f[0].abs() > 0.01));
        assert!(tail_audio[208..].iter().all(|&f| f == [0.0, 0.0]));
        assert!(out.drained());

        // Pushing a full >= 30 ms second utterance arms prebuffer again and starts immediately once >= 1440 frames.
        let two_frames: Vec<f32> = (0..480)
            .map(|i| (TAU * 700.0 * i as f32 / 16_000.0).sin() * 0.5)
            .collect();
        assert_eq!(out.push(&two_frames), 480);
        let (buf, is_silence) = drain_chunk(&out, 512);
        assert!(!is_silence);
        assert!(buf.iter().any(|&f| f[0].abs() > 0.01));
    }

    #[test]
    fn empty_reads_zero_fill_and_mark_silence() {
        let mock = MockBackendState::new();
        let out = Output::open_mock(mock);

        let (buf, is_silence) = drain_chunk(&out, 256);
        assert!(is_silence);
        assert!(buf.iter().all(|&f| f == [0.0, 0.0]));
    }

    #[test]
    fn health_state_latches_and_blocks_push_on_failure() {
        let mock = MockBackendState::new();
        let mut out = Output::open_mock(Arc::clone(&mock));
        assert!(out.healthy());
        assert_eq!(out.push(&[0.1; 100]), 100);

        mock.running.store(false, Ordering::Release);
        assert!(!out.healthy());
        assert_eq!(out.push(&[0.1; 100]), 0);

        // Health failure stays sticky even if flag flips back.
        mock.running.store(true, Ordering::Release);
        assert!(!out.healthy());

        let mock2 = MockBackendState::new();
        let mut out2 = Output::open_mock(Arc::clone(&mock2));
        out2.shared.healthy.store(false, Ordering::Release);
        assert!(!out2.healthy());
        assert_eq!(out2.push(&[0.2; 50]), 0);
    }

    #[test]
    fn concurrent_spsc_ring_stress_preserves_order_and_monotonicity() {
        let mock = MockBackendState::new();
        let mut out = Output::open_mock(mock);
        let shared = Arc::clone(&out.shared);

        // Push 16 kHz ramp in odd slices across ~1.5 seconds (>72k stereo frames, multiple ring wraps).
        let total_in = 24_000usize;
        let done = Arc::new(AtomicBool::new(false));
        let done_reader = Arc::clone(&done);

        let consumer = thread::spawn(move || {
            let mut frames_buf = vec![[0.0f32; 2]; 512];
            let mut prev = -1.0f32;
            let mut non_zero_seen = 0usize;
            while !done_reader.load(Ordering::Acquire) || shared.ring.readable_frames() > 0 {
                // SAFETY: Single consumer thread inside this test.
                let is_silence = unsafe {
                    shared.render_stereo_frames(frames_buf.as_mut_ptr(), frames_buf.len())
                };
                if !is_silence {
                    for &pair in &frames_buf {
                        assert_eq!(pair[0], pair[1]);
                        // Once steady past initial FIR warm-up, monotonic non-decreasing ramp holds.
                        if pair[0] > 0.05 {
                            assert!(
                                pair[0] + 1e-6 >= prev,
                                "non-monotonic value {pair:?} after {prev}"
                            );
                            prev = pair[0];
                            non_zero_seen += 1;
                        }
                    }
                } else {
                    thread::yield_now();
                }
            }
            non_zero_seen
        });

        let mut sent = 0usize;
        let mut scratch = Vec::with_capacity(257);
        while sent < total_in {
            scratch.clear();
            let batch = (total_in - sent).min(197);
            for i in 0..batch {
                // Linear ramp from 0.0 to 0.96 across 24,000 samples.
                let v = ((sent + i) as f32) / (total_in as f32) * 0.96;
                scratch.push(v);
            }
            let accepted = out.push(&scratch);
            if accepted == 0 {
                thread::yield_now();
            } else {
                sent += accepted;
            }
        }
        done.store(true, Ordering::Release);

        let non_zero_seen = consumer.join().expect("consumer thread");
        assert!(non_zero_seen > 50_000);
        assert!(out.drained());
    }
}
