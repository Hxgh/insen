//! Driver setup runs only in Settings. macOS Installer owns authorization.
use serde::Serialize;
use std::{path::Path, process::Command};

const DRIVER: &str = "/Library/Audio/Plug-Ins/HAL/Insen.driver";
const VERSION: &str = env!("INSEN_DRIVER_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Missing,
    Outdated,
    Damaged,
    Conflict,
    Restart,
    Ready,
}

fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        *n = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

pub(super) fn verify(bundle: &Path, id: &str) -> bool {
    Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--deep", "-R"])
        .arg(format!("=identifier \"{id}\""))
        .arg(bundle)
        .status()
        .is_ok_and(|s| s.success())
}

fn field(bundle: &Path, key: &str) -> Option<String> {
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn classify(installed: Option<[u32; 3]>, valid: bool, loaded: bool) -> State {
    let Some(installed) = installed.filter(|_| valid) else {
        return State::Damaged;
    };
    if installed < version(VERSION).expect("driver version") {
        State::Outdated
    } else if loaded {
        State::Ready
    } else {
        State::Restart
    }
}

fn inspect(path: &Path) -> State {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return State::Missing,
        Ok(meta)
            if meta.is_dir()
                && field(path, "CFBundleIdentifier").as_deref() == Some("io.insen.driver") => {}
        _ => return State::Conflict,
    }
    classify(
        field(path, "CFBundleShortVersionString")
            .as_deref()
            .and_then(version),
        verify(path, "io.insen.driver"),
        insen_core::output::available(),
    )
}

#[tauri::command]
pub async fn check_driver() -> Result<State, String> {
    tauri::async_runtime::spawn_blocking(|| inspect(Path::new(DRIVER)))
        .await
        .map_err(|_| "无法检查麦克风".into())
}

#[tauri::command]
pub async fn install_driver() -> Result<State, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let state = inspect(Path::new(DRIVER));
        if !matches!(state, State::Missing | State::Damaged | State::Outdated) {
            return Ok(state);
        }
        // Resolve from this helper, never from a path or command supplied by the WebView.
        let exe = std::env::current_exe().map_err(|_| "无法定位应声")?;
        let app = exe.ancestors().nth(6).ok_or("无法定位应声")?;
        if !app.starts_with("/Applications") {
            return Err("请先将应声拖入「应用程序」再打开".into());
        }
        let pkg = app.join("Contents/Resources/InsenDriver.pkg");
        if !pkg.is_file() || pkg.is_symlink() || !verify(app, "io.insen.app") {
            return Err("安装包校验失败，请重新下载应声".into());
        }
        // Wait for this Installer instance only. Its exit status cannot tell us
        // whether the user cancelled, so inspect the actual installation again.
        let opened = Command::new("/usr/bin/open")
            .args([
                "-n",
                "-W",
                "-a",
                "/System/Library/CoreServices/Installer.app",
            ])
            .arg(pkg)
            .status()
            .is_ok_and(|s| s.success());
        if !opened {
            return Err("无法打开系统安装器".into());
        }
        Ok(inspect(Path::new(DRIVER)))
    })
    .await
    .map_err(|_| "无法安装麦克风".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "checks the installed Insen HAL bundle and live Core Audio device"]
    fn installed_driver_is_ready() {
        assert_eq!(inspect(Path::new(DRIVER)), State::Ready);
    }

    #[test]
    fn check_version_signature_and_live_device_independently() {
        let current = version(VERSION);
        assert_eq!(classify(current, true, true), State::Ready);
        assert_eq!(classify(current, true, false), State::Restart);
        assert_eq!(classify(current, false, true), State::Damaged);
        assert_eq!(classify(version("0.1.0"), true, true), State::Outdated);
        assert_eq!(classify(version("1.10.0"), true, true), State::Ready);
        assert_eq!(classify(version("bad"), true, true), State::Damaged);
        assert!(version("0.2.10") > version("0.2.9"));
        assert_eq!(inspect(Path::new("/dev/null")), State::Conflict);
        assert_eq!(
            inspect(Path::new("/nonexistent/Insen.driver")),
            State::Missing
        );
    }
}
