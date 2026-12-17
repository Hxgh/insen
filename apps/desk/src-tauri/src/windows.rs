//! Windows has local preferences only. No resident bridge is started.
use insen_core::{
    CoreCommand, CoreStatus,
    config::{Config, MAX_GAIN},
};
use tauri::Manager;

#[tauri::command]
pub fn request(app: tauri::AppHandle, command: CoreCommand) -> Result<CoreStatus, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "无法定位设置目录")?;
    let mut config = Config::load(&dir).map_err(|_| "无法读取设置")?;
    let save = !matches!(command, CoreCommand::Status);
    match command {
        CoreCommand::Status => {}
        CoreCommand::SetGain { percent } => config.gain_percent = percent.min(MAX_GAIN),
        CoreCommand::ResetBindings => config.reset_bindings(),
        CoreCommand::SetBinding { button, binding } => {
            if binding.as_ref().is_some_and(|value| !value.valid()) {
                return Err("无效快捷键".into());
            }
            config.set_binding(button, binding);
        }
        _ => return Err("Windows 暂不支持连接遥控器".into()),
    }
    if save {
        std::fs::create_dir_all(&dir)
            .and_then(|_| config.save(&dir))
            .map_err(|_| "设置未保存")?;
    }
    Ok(CoreStatus {
        connection: "offline".into(),
        mapping: "offline".into(),
        gain: config.gain_percent,
        bindings: config.bindings,
        ..CoreStatus::default()
    })
}
