//! Native objects stay on the CoreBluetooth queue. Control and audio share the
//! same channel so that the final audio packet cannot overtake STREAM_STOP.

use crate::protocol::Capabilities;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
pub use crate::platform::macos::{Controller, start};

/// Bluetooth Battery Service 1.1, §3.2.1.2. External power and charging
/// are independent. A connected charger can be idle, even below 100%.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    pub wired: Option<bool>,
    pub charging: Option<bool>,
    // Keep the original BAS state on local IPC: "not charging" alone loses
    // the distinction between active/inactive discharge and other power flags.
    #[serde(default)]
    state: u16,
}

impl Power {
    pub fn decode(data: &[u8]) -> Option<Self> {
        let &[flags, lo, hi, ref rest @ ..] = data else {
            return None;
        };
        // Optional identifier, level and additional status follow the power word.
        let extra = 2 * (flags & 1) + ((flags >> 1) & 1) + ((flags >> 2) & 1);
        let state = u16::from_le_bytes([lo, hi]);
        if rest.len() < usize::from(extra) || state & 1 == 0 {
            return None;
        }
        let wireless = (state >> 3) & 3;
        let charge = (state >> 5) & 3;
        Some(Self {
            state,
            // Remotes like RC003 leave the wired bit 0 while USB-C is connected
            // and emit Discharging: Inactive (3) instead of Active (2) when idle or full.
            wired: match (state >> 1) & 3 {
                0 if charge == 3 && wireless == 0 => Some(true),
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            charging: match charge {
                1 => Some(true),
                2 | 3 => Some(false),
                _ => None,
            },
        })
    }
}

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
    Power(Option<Power>),
    Control(Vec<u8>),
    Audio(Vec<u8>),
    UpdateMapping,
    Shutdown(std::sync::mpsc::Sender<()>),
}

#[cfg(test)]
mod tests {
    use super::Power;

    #[test]
    fn cable_and_charge_are_independent() {
        let state = |word| {
            let p = Power::decode(&[0, word, 0]).unwrap();
            (p.wired, p.charging)
        };
        assert_eq!(state(0x41), (Some(false), Some(false)));
        assert_eq!(state(0x61), (Some(true), Some(false))); // RC003 idle/full on USB-C
        assert_eq!(state(0x69), (Some(false), Some(false)));
        assert_eq!(state(0x21), (Some(false), Some(true))); // RC003 on USB-C
        assert_eq!(state(0x23), (Some(true), Some(true)));
        assert_eq!(state(0x63), (Some(true), Some(false)));
        assert_eq!(state(0x03), (Some(true), None));
        assert_eq!(state(0x25), (None, Some(true)));
        assert_eq!(state(0x45), (None, Some(false)));
        assert_eq!(state(0x07), (None, None));
    }

    #[test]
    fn power_snapshot_keeps_the_bluetooth_state_and_accepts_older_cores() {
        let power = Power::decode(&[0, 0x21, 0x02]).unwrap();
        assert_eq!(serde_json::to_value(power).unwrap()["state"], 0x0221);
        let old: Power = serde_json::from_str(r#"{"wired":false,"charging":true}"#).unwrap();
        assert_eq!(old.charging, Some(true));
    }

    #[test]
    fn missing_battery_or_truncated_status_cannot_start_charging() {
        for bytes in [&[][..], &[0, 0x23], &[0, 0x22, 0], &[7, 0x23, 0, 1, 0, 100]] {
            assert_eq!(Power::decode(bytes), None);
        }
        let full = Power::decode(&[7, 0x23, 2, 1, 0, 100, 0]).unwrap();
        assert_eq!(full, Power::decode(&[0, 0x23, 2]).unwrap());
        assert_eq!((full.wired, full.charging), (Some(true), Some(true)));
    }
}
