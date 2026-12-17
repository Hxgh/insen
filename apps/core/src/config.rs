use crate::bindings::{Binding, Bindings, Button, Mode};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};
#[cfg(unix)]
use std::{
    fs::{DirBuilder, Permissions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

pub const MAX_GAIN: u16 = 400;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub gain_percent: u16,
    pub preferred_device_id: Option<String>,
    pub preferred_model: Option<String>,
    #[serde(default)]
    pub bindings: Bindings,
    // v0.1 stored an explicit switch. A missing switch in v0.2.0–3 means
    // the voice preset has not been offered yet.
    voice_key: bool,
    #[serde(default)]
    button_presets: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gain_percent: 100,
            preferred_device_id: None,
            preferred_model: None,
            voice_key: cfg!(target_os = "macos"),
            button_presets: true,
            bindings: if cfg!(target_os = "macos") {
                let tap = |keys| Binding {
                    keys,
                    mode: Mode::Tap,
                };
                let hold = |key| Binding {
                    keys: vec![key],
                    mode: Mode::Hold,
                };
                Bindings::from([
                    (Button::Voice, Binding::native_fn()),
                    (Button::Power, hold(53)),
                    (Button::Back, hold(51)),
                    (Button::Menu, hold(110)),
                    (Button::Home, tap(vec![63, 103])),
                    (Button::Tv, tap(vec![55, 48])),
                ])
            } else {
                Bindings::new()
            },
        }
    }
}

#[cfg(unix)]
pub fn prepare(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("设置目录不可用"));
    }
    fs::set_permissions(dir, Permissions::from_mode(0o700))
}

impl Config {
    pub fn load(dir: &Path) -> io::Result<Self> {
        match fs::read(dir.join("config.json")) {
            Ok(bytes) => {
                let mut value: Self = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
                value.gain_percent = value.gain_percent.min(MAX_GAIN);
                if value.voice_key {
                    value
                        .bindings
                        .entry(Button::Voice)
                        .or_insert_with(Binding::native_fn);
                }
                value.bindings.retain(|_, binding| binding.valid());
                if !value.button_presets {
                    for (button, binding) in Self::default().bindings {
                        if button != Button::Voice {
                            value.bindings.entry(button).or_insert(binding);
                        }
                    }
                    value.button_presets = true;
                }
                Ok(value)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn set_binding(&mut self, button: Button, binding: Option<Binding>) {
        if button == Button::Voice {
            self.voice_key = binding.is_some();
        }
        if let Some(value) = binding {
            self.bindings.insert(button, value);
        } else {
            self.bindings.remove(&button);
        }
    }

    pub fn reset_bindings(&mut self) {
        let defaults = Self::default();
        self.bindings = defaults.bindings;
        self.voice_key = defaults.voice_key;
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let tmp = dir.join("config.json.tmp");
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.write(true).create_new(true).open(&tmp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        drop(file);
        fs::rename(tmp, dir.join("config.json"))
    }
}

#[cfg(unix)]
pub fn default_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("缺少用户目录"))
        .join("Library/Application Support/Insen")
}
