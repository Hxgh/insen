//! Native objects stay on the CoreBluetooth queue. Control and audio share the
//! same channel so that the final audio packet cannot overtake STREAM_STOP.

use crate::protocol::Capabilities;

#[cfg(target_os = "macos")]
pub use crate::platform::macos::{Controller, start};

#[derive(Debug)]
pub enum Event {
    Devices(Vec<(String, String)>),
    State(&'static str),
    Ready {
        id: String,
        name: String,
        model: Option<String>,
        caps: Capabilities,
    },
    Battery(u8),
    Control(Vec<u8>),
    Audio(Vec<u8>),
    UpdateMapping,
    Shutdown(std::sync::mpsc::Sender<()>),
}
