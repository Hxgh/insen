use crate::{
    audio::ImaAdpcmDecoder,
    protocol::{Capabilities, ControlEvent, FrameAccumulator, parse_control},
};
use std::time::{Duration, Instant};

const LATE_PACKET: Duration = Duration::from_millis(300);
pub(crate) const LOST_STOP: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct VoiceSession {
    frame_size: Option<usize>,
    frames: FrameAccumulator,
    decoder: ImaAdpcmDecoder,
    last_packet: Option<Instant>,
    stopped: Option<Instant>,
}

impl VoiceSession {
    pub fn ready(&mut self, caps: Capabilities) {
        *self = Self::default();
        if caps.accepts_audio().is_ok() && caps.frame_size > 0 {
            self.frame_size = Some(caps.frame_size);
        }
    }

    pub fn active(&self) -> bool {
        self.last_packet.is_some()
    }

    fn stop(&mut self, now: Instant) {
        self.last_packet = None;
        self.stopped = Some(now);
        self.frames.reset();
        self.decoder.reset(0, 0);
    }

    pub fn expire(&mut self, now: Instant) {
        if self
            .last_packet
            .is_some_and(|last| now.duration_since(last) >= LOST_STOP)
        {
            self.stop(now);
        }
    }

    pub fn control(&mut self, packet: &[u8], now: Instant) {
        if self.frame_size.is_none() {
            return;
        }
        match parse_control(packet) {
            Ok(ControlEvent::MicrophoneOpenRequested) => self.stopped = None,
            Ok(ControlEvent::StreamStart { codec: 2, .. }) => {
                self.frames.reset();
                self.decoder.reset(0, 0);
                self.last_packet = Some(now);
                self.stopped = None;
            }
            Ok(ControlEvent::AudioSync {
                predictor,
                step_index,
            }) => {
                self.frames.reset();
                self.decoder.reset(predictor, step_index);
            }
            Ok(ControlEvent::StreamStop(_)) => self.stop(now),
            _ => {}
        }
    }

    pub fn audio_into(&mut self, packet: &[u8], now: Instant, gain: u16, out: &mut Vec<f32>) {
        out.clear();
        let Some(size) = self.frame_size else {
            return;
        };
        if packet.is_empty()
            || self
                .stopped
                .is_some_and(|end| now.duration_since(end) < LATE_PACKET)
        {
            return;
        }
        // Some firmware delivers the first audio notification before START.
        self.last_packet = Some(now);
        self.stopped = None;
        self.frames.append_with(packet, size, |frame| {
            self.decoder.decode(frame, gain, out);
        });
    }

    pub fn audio(&mut self, packet: &[u8], now: Instant, gain: u16) -> Vec<f32> {
        let mut output = Vec::new();
        self.audio_into(packet, now, gain, &mut output);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connected() -> VoiceSession {
        let mut session = VoiceSession::default();
        session.ready(Capabilities::parse(&[11, 1, 0, 2, 3, 0, 3]).unwrap());
        session
    }

    #[test]
    fn handshake_required_and_sync_discards_partial_frame() {
        let t = Instant::now();
        let mut s = VoiceSession::default();
        assert!(s.audio(&[1, 2, 3], t, 100).is_empty());
        s = connected();
        s.control(&[4, 3, 2, 1], t);
        assert!(s.audio(&[1, 2], t, 100).is_empty());
        s.control(&[10, 0, 0, 0, 0x40, 0, 0], t);
        assert!(s.audio(&[0], t, 100).is_empty());
        assert_eq!(s.audio(&[0; 5], t, 100), [0.5; 12]);
    }

    #[test]
    fn release_discards_late_packets_but_new_press_starts_immediately() {
        let t = Instant::now();
        let mut s = connected();
        let first = s.audio(&[0x17; 3], t, 100);
        assert_eq!(first.len(), 6);
        s.control(&[0], t);
        assert!(!s.active());
        assert!(
            s.audio(&[0; 3], t + Duration::from_millis(299), 100)
                .is_empty()
        );
        s.control(&[4, 3, 2, 2], t + Duration::from_millis(299));
        assert_eq!(
            s.audio(&[0x17; 3], t + Duration::from_millis(299), 100),
            first
        );
    }

    #[test]
    fn fresh_open_allows_implicit_audio_after_a_short_pause() {
        let mut s = connected();
        let now = Instant::now();
        s.control(&[0], now);
        s.control(&[8], now);
        assert_eq!(s.audio(&[0; 3], now, 100).len(), 6);
    }

    #[test]
    fn timeout_and_disconnect_clear_decoder_state() {
        let t = Instant::now();
        let mut s = connected();
        s.audio(&[0x77; 5], t, 100);
        s.expire(t + LOST_STOP);
        assert!(!s.active());
        assert_eq!(s.audio(&[0; 3], t + LOST_STOP + LATE_PACKET, 100), [0.; 6]);
        s = VoiceSession::default();
        assert!(s.audio(&[0; 3], t, 100).is_empty());
    }
}
