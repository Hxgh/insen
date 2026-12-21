//! Only a menu bar request should create the installed settings WebView.
use crate::{driver, kit::lifecycle};
use insen_core::{config::default_dir, ipc};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn parent_app(exe: &Path) -> Option<&Path> {
    let app = exe.ancestors().nth(6)?;
    let in_applications = app.starts_with("/Applications")
        || std::env::var_os("HOME")
            .is_some_and(|home| app.starts_with(Path::new(&home).join("Applications")));
    (in_applications
        && app.extension()? == "app"
        && exe.ends_with("Contents/Helpers/InsenSettings.app/Contents/MacOS/insen-desk")
        && lifecycle::is_valid_installed_exe(exe))
    .then_some(app)
}

pub(crate) fn installed_app() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|_| "无法定位应声")?;
    parent_app(&exe)
        .map(Path::to_path_buf)
        .ok_or_else(|| "请先将应声拖入「应用程序」再打开".into())
}

fn ensure_core(app: &Path) -> Result<(), String> {
    ipc::ensure_running(&default_dir(), || {
        let core = app.join("Contents/MacOS/insen-core");
        if !core.is_file() || core.is_symlink() || !driver::verify(app, "io.insen.app") {
            return Err("应声校验失败，请重新安装".into());
        }
        Command::new("/usr/bin/open")
            .arg("-g")
            .arg(app)
            .status()
            .ok()
            .filter(|status| status.success())
            .map(|_| ())
            .ok_or_else(|| "无法启动应声".into())
    })
}

pub fn restore_background() -> bool {
    if std::env::args_os().any(|arg| arg == "--settings") {
        return false;
    }
    std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(parent_app)
        .is_some_and(|app| ensure_core(app).is_ok())
}

#[tauri::command]
pub async fn start_core() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| ensure_core(&installed_app()?))
        .await
        .map_err(|_| "无法启动应声")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_restore_from_the_installed_nested_helper() {
        let helper = "Contents/Helpers/InsenSettings.app/Contents/MacOS/insen-desk";
        let app = Path::new("/Applications/Insen.app");
        assert_eq!(parent_app(&app.join(helper)), Some(app));
        if let Some(home) = std::env::var_os("HOME") {
            let user_app = PathBuf::from(home).join("Applications/Insen.app");
            assert_eq!(parent_app(&user_app.join(helper)), Some(user_app.as_path()));
        }
        for dir in [
            "/Volumes/Insen/Insen.app",
            "/Applications/target/Insen.app",
            "/Applications/Insen",
            "/tmp/Insen.app",
        ] {
            assert_eq!(parent_app(&Path::new(dir).join(helper)), None);
        }
        assert_eq!(parent_app(&app.join("Contents/MacOS/insen-core")), None);
        assert_eq!(parent_app(&app.join(helper).with_file_name("other")), None);
    }
}
