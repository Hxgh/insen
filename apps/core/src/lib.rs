#[cfg(target_os = "macos")]
pub mod admission;
pub mod audio;
pub mod bindings;
pub mod bluetooth;
pub mod config;
pub mod core;
#[cfg(unix)]
pub mod ipc;
#[cfg(target_os = "macos")]
mod mapping;
#[cfg(target_os = "macos")]
pub mod output;
pub mod platform;
pub mod protocol;
pub mod session;
#[cfg(target_os = "macos")]
mod shortcut;
#[cfg(target_os = "macos")]
pub mod voicekey;
#[cfg(target_os = "macos")]
pub mod worker;

pub use core::{Core, CoreCommand, CoreStatus};
