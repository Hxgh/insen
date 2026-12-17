#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod driver;
#[allow(dead_code)]
mod kit {
    pub mod macos;
    pub mod updater;
    pub mod window;
    pub mod windows;
}
#[cfg(target_os = "macos")]
mod recorder;
#[cfg(target_os = "macos")]
mod update;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use insen_core::{CoreCommand, CoreStatus, config::default_dir, ipc};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Mutex};
use tauri::{LogicalPosition, LogicalSize, Manager, Position, Size, WindowEvent};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct WindowBounds {
    x: Option<i32>,
    y: Option<i32>,
    width: u32,
    height: u32,
    maximized: Option<bool>,
}

struct WindowGeometry {
    bounds_path: PathBuf,
    min_size: (u32, u32),
    max_size: (u32, u32),
    bounds: Mutex<WindowBounds>,
}

impl WindowGeometry {
    fn new(bounds_path: PathBuf) -> Self {
        #[cfg(target_os = "macos")]
        let default_size = (740, 640);
        #[cfg(not(target_os = "macos"))]
        let default_size = (620, 520);
        let min_size = (550, 460);
        let max_size = (3840, 2400);
        let mut initial = WindowBounds {
            x: None,
            y: None,
            width: default_size.0,
            height: default_size.1,
            maximized: Some(false),
        };
        if let Some(saved) = std::fs::read(&bounds_path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<WindowBounds>(&raw).ok())
            .filter(|s| kit::window::is_valid_size(s.width, s.height, min_size, max_size))
        {
            initial = saved;
        }
        Self {
            bounds_path,
            min_size,
            max_size,
            bounds: Mutex::new(initial),
        }
    }

    fn compute_restore(&self, window: &tauri::WebviewWindow) -> (kit::window::Rect, bool) {
        let saved = *self.bounds.lock().unwrap_or_else(|e| e.into_inner());
        let monitors: Vec<kit::window::Rect> = window
            .available_monitors()
            .unwrap_or_default()
            .into_iter()
            .map(monitor_to_work_rect)
            .collect();
        let fallback_work = window
            .primary_monitor()
            .ok()
            .flatten()
            .map(monitor_to_work_rect)
            .or_else(|| monitors.first().copied())
            .unwrap_or(kit::window::Rect {
                x: 0,
                y: 0,
                width: 1440,
                height: 900,
            });

        let candidate = kit::window::Rect {
            x: saved.x.unwrap_or(0),
            y: saved.y.unwrap_or(0),
            width: saved.width,
            height: saved.height,
        };
        let rect = if saved.x.is_some()
            && saved.y.is_some()
            && kit::window::intersects_any(candidate, &monitors)
        {
            let work = kit::window::best_work_area(candidate, &monitors).unwrap_or(fallback_work);
            kit::window::restore(candidate, work, self.min_size)
        } else {
            let size = (
                candidate.width.max(self.min_size.0),
                candidate.height.max(self.min_size.1),
            );
            kit::window::center_in_work(size, fallback_work)
        };
        (rect, saved.maximized.unwrap_or(false))
    }

    fn record_size(&self, width: u32, height: u32, maximized: bool) {
        if let Ok(mut guard) = self.bounds.lock() {
            guard.maximized = Some(maximized);
            if !maximized && kit::window::is_valid_size(width, height, self.min_size, self.max_size)
            {
                guard.width = width;
                guard.height = height;
            }
        }
        self.save();
    }

    fn record_position(&self, x: i32, y: i32) {
        if let Ok(mut guard) = self.bounds.lock() {
            guard.x = Some(x);
            guard.y = Some(y);
        }
        self.save();
    }

    fn save(&self) {
        let snapshot = *self.bounds.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.bounds_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&snapshot) {
            let tmp = self.bounds_path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &self.bounds_path);
            } else {
                let _ = std::fs::write(&self.bounds_path, &bytes);
            }
        }
    }
}

fn monitor_to_work_rect(monitor: tauri::Monitor) -> kit::window::Rect {
    let scale = monitor.scale_factor();
    let wa = monitor.work_area();
    let pos = wa.position.to_logical::<i32>(scale);
    let size = wa.size.to_logical::<u32>(scale);
    kit::window::Rect {
        x: pos.x,
        y: pos.y,
        width: size.width.max(1),
        height: size.height.max(1),
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
async fn request(command: CoreCommand) -> Result<CoreStatus, String> {
    tauri::async_runtime::spawn_blocking(move || ipc::request(&default_dir(), command))
        .await
        .map_err(|_| "无法连接应声".to_owned())?
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn open_bluetooth(privacy: bool) -> Result<(), String> {
    let url = if privacy {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Bluetooth"
    } else {
        "x-apple.systempreferences:com.apple.BluetoothSettings"
    };
    std::process::Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| ())
        .ok_or("无法打开系统设置".into())
}

#[tauri::command]
fn sync_snap_button(
    window: tauri::WebviewWindow,
    visible: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    kit::windows::sync_snap_button(&window, visible, x, y, width, height);
}

fn main() {
    let builder = tauri::Builder::default().setup(|app| {
        let dir = app
            .path()
            .app_local_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("insen-settings"));
        let geometry = WindowGeometry::new(dir.join("window.json"));
        let window = app.get_webview_window("settings").expect("settings");
        let (rect, restore_max) = geometry.compute_restore(&window);
        let _ = window.set_size(Size::Logical(LogicalSize::new(
            f64::from(rect.width),
            f64::from(rect.height),
        )));
        let _ = window.set_position(Position::Logical(LogicalPosition::new(
            f64::from(rect.x),
            f64::from(rect.y),
        )));
        #[cfg(windows)]
        {
            kit::windows::configure_webview(&window);
            if restore_max {
                let _ = window.maximize();
            }
        }
        #[cfg(not(windows))]
        let _ = restore_max;
        #[cfg(target_os = "macos")]
        {
            let _ = kit::macos::unified_with_id(&window, "io.insen.settings.titlebar");
            recorder::install(window.clone());
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                update::cleanup_cache(app_handle).await;
            });
        }
        app.manage(geometry);
        let _ = window.show();
        Ok(())
    });

    #[cfg(target_os = "macos")]
    let builder =
        builder
            .manage(update::Updater::default())
            .invoke_handler(tauri::generate_handler![
                request,
                update::check_update,
                update::download_update,
                update::control_update,
                update::open_update,
                driver::check_driver,
                driver::install_driver,
                open_bluetooth,
                recorder::record_shortcut,
                sync_snap_button
            ]);
    #[cfg(windows)]
    let builder =
        builder.invoke_handler(tauri::generate_handler![windows::request, sync_snap_button]);

    builder
        .on_window_event(|window, event| match event {
            WindowEvent::Resized(size) => {
                #[cfg(target_os = "macos")]
                if let Some(wv) = window.app_handle().get_webview_window(window.label()) {
                    kit::macos::refresh(&wv);
                }
                if let Some(geometry) = window.try_state::<WindowGeometry>() {
                    let scale = window.scale_factor().unwrap_or(1.0);
                    let logical = size.to_logical::<u32>(scale);
                    let maximized = window.is_maximized().unwrap_or(false);
                    geometry.record_size(logical.width, logical.height, maximized);
                }
            }
            WindowEvent::Moved(pos) => {
                if let Some(geometry) = window.try_state::<WindowGeometry>()
                    && !window.is_maximized().unwrap_or(false)
                {
                    let scale = window.scale_factor().unwrap_or(1.0);
                    let logical = pos.to_logical::<i32>(scale);
                    geometry.record_position(logical.x, logical.y);
                }
            }
            WindowEvent::Focused(_) => {
                #[cfg(target_os = "macos")]
                if let Some(wv) = window.app_handle().get_webview_window(window.label()) {
                    kit::macos::refresh(&wv);
                }
            }
            WindowEvent::CloseRequested { .. } => {
                if let Some(geometry) = window.try_state::<WindowGeometry>() {
                    geometry.save();
                }
            }
            WindowEvent::Destroyed => {
                window.app_handle().exit(0);
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("无法启动应声设置");
}
