//! Insen's fixed-format Core Audio loopback device. Only the host calls into this library.
#![cfg(target_os = "macos")]

mod io;
mod plugin;
mod properties;

use objc2_core_audio::kAudioObjectPlugInObject;

const PLUGIN: u32 = kAudioObjectPlugInObject;
const DEVICE: u32 = 2;
const INPUT: u32 = 3;
const OUTPUT: u32 = 4;
const RATE: f64 = 48_000.0;
// AudioServerPlugIn.h requires at least 10,923 frames per clock landmark.
// This is independent of the much smaller IO buffers processed in each cycle.
const PERIOD: u32 = 16_384;
