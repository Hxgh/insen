use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const ATVV_SERVICE_UUID: &str = "AB5E0001-5A21-4F05-BC7D-AF01F617B664";
pub const ATVV_TRANSMIT_UUID: &str = "AB5E0002-5A21-4F05-BC7D-AF01F617B664";
pub const ATVV_AUDIO_UUID: &str = "AB5E0003-5A21-4F05-BC7D-AF01F617B664";
pub const ATVV_CONTROL_UUID: &str = "AB5E0004-5A21-4F05-BC7D-AF01F617B664";
pub const GET_CAPABILITIES_V10: &[u8] = &[0x0A, 0x01, 0x00, 0x00, 0x03, 0x03];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("packet is too short")]
    TooShort,
    #[error("unexpected opcode 0x{0:02x}")]
    UnexpectedOpcode(u8),
    #[error("unsupported sample rate {0} Hz")]
    UnsupportedSampleRate(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub version: u16,
    pub codecs: u8,
    pub interaction: u8,
    pub frame_size: usize,
    pub selected_codec: u8,
    pub sample_rate: u32,
}

impl Capabilities {
    pub fn parse(data: &[u8]) -> Result<Self, ProtocolError> {
        if data.len() < 7 {
            return Err(ProtocolError::TooShort);
        }
        if data[0] != 0x0B {
            return Err(ProtocolError::UnexpectedOpcode(data[0]));
        }
        let version = u16::from_be_bytes([data[1], data[2]]);
        let (codecs, interaction) = if version >= 0x0100 {
            let mut codecs = data[3];
            let mut interaction = data[4];
            if codecs == 0 && data.len() >= 9 && data[4] & 0x03 != 0 {
                codecs = data[4];
                interaction = 0x03;
            }
            (codecs, interaction)
        } else {
            if data.len() < 9 {
                return Err(ProtocolError::TooShort);
            }
            (data[4], 0)
        };
        let frame_size = match u16::from_be_bytes([data[5], data[6]]) {
            0 => 120,
            size => usize::from(size),
        };
        let selected_codec = if codecs & 0x02 != 0 { 0x02 } else { 0x01 };
        let sample_rate = if selected_codec == 0x02 {
            16_000
        } else {
            8_000
        };
        Ok(Self {
            version,
            codecs,
            interaction,
            frame_size,
            selected_codec,
            sample_rate,
        })
    }

    pub fn accepts_audio(&self) -> Result<(), ProtocolError> {
        if self.sample_rate == 16_000 {
            Ok(())
        } else {
            Err(ProtocolError::UnsupportedSampleRate(self.sample_rate))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamStopReason {
    RemoteRelease,
    RemoteTimeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEvent {
    Capabilities(Capabilities),
    MicrophoneOpenRequested,
    StreamStart {
        interaction: u8,
        codec: u8,
        session_id: u8,
    },
    StreamStop(StreamStopReason),
    AudioSync {
        predictor: i16,
        step_index: u8,
    },
}

pub fn parse_control(data: &[u8]) -> Result<ControlEvent, ProtocolError> {
    let Some(&opcode) = data.first() else {
        return Err(ProtocolError::TooShort);
    };
    match opcode {
        0x0B => Ok(ControlEvent::Capabilities(Capabilities::parse(data)?)),
        0x08 => Ok(ControlEvent::MicrophoneOpenRequested),
        0x04 => {
            if data.len() < 3 {
                return Err(ProtocolError::TooShort);
            }
            Ok(ControlEvent::StreamStart {
                interaction: data[1],
                codec: data[2],
                session_id: data.get(3).copied().unwrap_or(0),
            })
        }
        0x00 => Ok(ControlEvent::StreamStop(if data.get(1) == Some(&0x08) {
            StreamStopReason::RemoteTimeout
        } else {
            StreamStopReason::RemoteRelease
        })),
        0x0A => {
            if data.len() < 7 {
                return Err(ProtocolError::TooShort);
            }
            Ok(ControlEvent::AudioSync {
                predictor: i16::from_be_bytes([data[4], data[5]]),
                step_index: data[6],
            })
        }
        other => Err(ProtocolError::UnexpectedOpcode(other)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicCommand {
    Open { version: u16, codec: u8 },
    Close { version: u16, session_id: u8 },
    Extend { version: u16, session_id: u8 },
}

impl MicCommand {
    pub fn encode(self) -> Option<Vec<u8>> {
        match self {
            Self::Open { version, codec } => Some(if version >= 0x0100 {
                vec![0x0C, 0x00]
            } else {
                vec![0x0C, 0x00, codec]
            }),
            Self::Close {
                version,
                session_id,
            } => Some(if version >= 0x0100 {
                vec![0x0D, session_id]
            } else {
                vec![0x0D]
            }),
            Self::Extend {
                version,
                session_id,
            } => (version >= 0x0100).then(|| vec![0x0E, session_id]),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct FrameAccumulator {
    pending: Vec<u8>,
}

impl FrameAccumulator {
    pub fn append_with(&mut self, data: &[u8], frame_size: usize, mut on_frame: impl FnMut(&[u8])) {
        if frame_size == 0 {
            return;
        }
        self.pending.extend_from_slice(data);
        let complete = self.pending.len() / frame_size * frame_size;
        if complete == 0 {
            return;
        }
        for frame in self.pending[..complete].chunks_exact(frame_size) {
            on_frame(frame);
        }
        self.pending.drain(..complete);
    }

    pub fn append(&mut self, data: &[u8], frame_size: usize) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        self.append_with(data, frame_size, |frame| frames.push(frame.to_vec()));
        frames
    }
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
    pub fn reset(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v1_capabilities_and_prefers_16khz() {
        let caps = Capabilities::parse(&[0x0B, 0x01, 0x00, 0x03, 0x03, 0x00, 0x78]).unwrap();
        assert_eq!(caps.frame_size, 120);
        assert_eq!(caps.sample_rate, 16_000);
        assert!(caps.accepts_audio().is_ok());
    }

    #[test]
    fn zero_frame_size_and_legacy_layout() {
        for packet in [&[11, 1, 0, 0, 2, 0, 0, 0, 0], &[11, 0, 9, 0, 2, 0, 0, 0, 0]] {
            let caps = Capabilities::parse(packet).unwrap();
            assert_eq!((caps.frame_size, caps.sample_rate), (120, 16_000));
        }
        assert!(parse_control(&[4, 1]).is_err());
        assert!(parse_control(&[10; 6]).is_err());
    }
    #[test]
    fn rejects_8khz_capabilities() {
        let caps = Capabilities::parse(&[0x0B, 0x01, 0x00, 0x01, 0x03, 0x00, 0x78]).unwrap();
        assert_eq!(
            caps.accepts_audio(),
            Err(ProtocolError::UnsupportedSampleRate(8_000))
        );
    }

    #[test]
    fn parses_stream_and_sync_events() {
        assert_eq!(
            parse_control(&[0x04, 0x03, 0x02, 0x09]).unwrap(),
            ControlEvent::StreamStart {
                interaction: 3,
                codec: 2,
                session_id: 9
            }
        );
        assert_eq!(
            parse_control(&[0x0A, 0, 0, 0, 0xFF, 0xF0, 7]).unwrap(),
            ControlEvent::AudioSync {
                predictor: -16,
                step_index: 7
            }
        );
        assert_eq!(
            parse_control(&[0, 8]).unwrap(),
            ControlEvent::StreamStop(StreamStopReason::RemoteTimeout)
        );
    }

    #[test]
    fn accumulates_frames_and_leaves_partial_bytes() {
        let mut acc = FrameAccumulator::default();
        assert_eq!(acc.append(&[1, 2, 3, 4, 5], 3), vec![vec![1, 2, 3]]);
        assert_eq!(acc.pending_len(), 2);
        assert_eq!(acc.append(&[6], 3), vec![vec![4, 5, 6]]);
    }
}
