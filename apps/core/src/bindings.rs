use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(any(target_os = "macos", test))]
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    Voice,
    Power,
    Up,
    Left,
    Ok,
    Right,
    Down,
    Back,
    VolumeUp,
    Home,
    VolumeDown,
    Menu,
    Tv,
}

impl Button {
    pub const ALL: [Self; 13] = [
        Self::Voice,
        Self::Power,
        Self::Up,
        Self::Left,
        Self::Ok,
        Self::Right,
        Self::Down,
        Self::Back,
        Self::VolumeUp,
        Self::Home,
        Self::VolumeDown,
        Self::Menu,
        Self::Tv,
    ];

    // Xiaomi keyboard report 1, HID usage page 7. Some revisions send I for voice.
    pub fn usages(self) -> &'static [u16] {
        match self {
            Self::Voice => &[0x3e, 0x0c],
            Self::Power => &[0x66],
            Self::Up => &[0x52],
            Self::Left => &[0x50],
            Self::Ok => &[0x28],
            Self::Right => &[0x4f],
            Self::Down => &[0x51],
            Self::Back => &[0xf1],
            Self::VolumeUp => &[0x80],
            Self::Home => &[0x4a],
            Self::VolumeDown => &[0x81],
            Self::Menu => &[0x65],
            Self::Tv => &[0x35],
        }
    }

    pub fn from_usage(usage: u16) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|button| button.usages().contains(&usage))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Hold,
    Tap,
}

pub type Bindings = BTreeMap<Button, Binding>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub keys: Vec<u16>,
    pub mode: Mode,
}

fn modifier(code: u16) -> bool {
    matches!(code, 54..=56 | 58..=63)
}

impl Binding {
    pub fn native_fn() -> Self {
        Self {
            keys: vec![63],
            mode: Mode::Hold,
        }
    }

    pub fn valid(&self) -> bool {
        // One physical chord, never text or a sequence of commands.
        (1..=6).contains(&self.keys.len())
            && self.keys.iter().enumerate().all(|(i, key)| {
                matches!(*key, 0..=51 | 53..=56 | 58..=65 | 67 | 69 | 71 | 75 | 76 | 78..=92 | 96..=101 | 103 | 105..=107 | 109..=111 | 113..=126)
                    && !self.keys[..i].contains(key)
            })
            && self.keys.iter().filter(|&&code| !modifier(code)).count() <= 1
    }
}

// A held button stays down until release. A tap ends promptly even if the
// remote keeps reporting the same button. Never retrigger until a real up.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub(crate) struct Presses {
    down: BTreeMap<Button, Instant>,
}

#[cfg(any(target_os = "macos", test))]
impl Presses {
    pub fn change(&mut self, buttons: &[Button], now: Instant) {
        self.down
            .retain(|b, _| *b == Button::Voice || buttons.contains(b));
        for &button in buttons.iter().filter(|&&b| b != Button::Voice) {
            self.down.entry(button).or_insert(now);
        }
    }

    // Only the paired remote's ATVV session owns Voice. HID snapshots may be
    // empty while audio is still arriving, or contain both F5 and I.
    pub fn voice(&mut self, active: bool, now: Instant) {
        if active {
            self.down.entry(Button::Voice).or_insert(now);
        } else {
            self.down.remove(&Button::Voice);
        }
    }

    pub fn current(&self, mappings: &Bindings, now: Instant) -> (Vec<u16>, Option<Duration>) {
        let mut keys = Vec::new();
        let mut timeout: Option<Duration> = None;
        for (button, &start) in &self.down {
            let Some(binding) = mappings.get(button) else {
                continue;
            };
            let limit = match binding.mode {
                Mode::Tap => Duration::from_millis(45),
                Mode::Hold => Duration::from_secs(90),
            };
            let elapsed = now.duration_since(start);
            if elapsed >= limit {
                continue;
            }
            let remaining = limit - elapsed;
            timeout = Some(timeout.map_or(remaining, |old| old.min(remaining)));
            for &code in &binding.keys {
                if !keys.contains(&code) {
                    keys.push(code);
                }
            }
        }
        keys.sort_by_key(|&code| !modifier(code));
        (keys, timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_usages_identify_one_button() {
        for b in Button::ALL {
            for &code in b.usages() {
                assert_eq!(Button::from_usage(code), Some(b));
            }
        }
        assert_eq!(Button::from_usage(0), None);
    }

    #[test]
    fn accepts_modifiers_only_and_chords_but_not_sequences() {
        for keys in [vec![62], vec![63, 49], vec![59, 58], vec![59, 56, 55, 40]] {
            assert!(
                Binding {
                    keys,
                    mode: Mode::Hold
                }
                .valid()
            );
        }
        for keys in [
            vec![],
            vec![58, 58],
            vec![1, 2],
            vec![57],
            vec![127],
            vec![65535],
        ] {
            assert!(
                !Binding {
                    keys,
                    mode: Mode::Tap
                }
                .valid()
            );
        }
    }

    #[test]
    fn voice_session_owns_fn_across_hid_snapshots() {
        let t = Instant::now();
        let map = Bindings::from([(Button::Voice, Binding::native_fn())]);
        let mut p = Presses::default();
        p.change(&[Button::Voice], t);
        assert!(p.current(&map, t).0.is_empty());
        p.voice(true, t);
        p.change(&[], t);
        assert_eq!(p.current(&map, t).0, [63]);
        let later = t + Duration::from_secs(3);
        p.voice(true, later);
        assert_eq!(
            p.current(&map, later),
            (vec![63], Some(Duration::from_secs(87)))
        );
        p.voice(false, later);
        p.change(&[Button::Voice], later);
        assert_eq!(p.current(&map, later), (vec![], None));
    }

    #[test]
    fn independent_buttons_share_modifiers_and_dont_retrigger() {
        let mut p = Presses::default();
        let t = Instant::now();
        let map = Bindings::from([
            (
                Button::Voice,
                Binding {
                    keys: vec![49, 62],
                    mode: Mode::Hold,
                },
            ),
            (
                Button::Ok,
                Binding {
                    keys: vec![62, 55, 1],
                    mode: Mode::Tap,
                },
            ),
        ]);
        p.voice(true, t);
        p.change(&[Button::Ok], t);
        assert_eq!(
            p.current(&map, t),
            (vec![62, 55, 49, 1], Some(Duration::from_millis(45)))
        );
        let later = t + Duration::from_millis(50);
        p.change(&[Button::Voice, Button::Ok], later);
        assert_eq!(p.current(&map, later).0, [62, 49]);
        assert_eq!(p.current(&map, t + Duration::from_secs(90)), (vec![], None));
        p.voice(false, later);
        p.change(&[], later);
        p.change(&[Button::Ok], later);
        assert_eq!(p.current(&map, later).0, [62, 55, 1]);
    }
}
