#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod driver;
#[cfg(target_os = "macos")]
mod launch;
#[allow(dead_code)]
mod kit {
    pub mod lifecycle;
    pub mod macos;
    #[cfg(target_os = "macos")]
    pub mod update_verify;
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
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, LogicalPosition, LogicalSize, Manager, Position, Size, WindowEvent};

const SINGLE_INSTANCE_MAGIC: &str = "insen-settings-focus";

fn instance_port_file() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("io.insen.settings")
            .join("settings-instance.port");
    }
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("io.insen.settings")
            .join("settings-instance.port");
    }
    std::env::temp_dir().join("io.insen.settings.port")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct DeskPrefs {
    header: String,
}

impl Default for DeskPrefs {
    fn default() -> Self {
        Self {
            header: "standard".to_owned(),
        }
    }
}

fn normalize_header(raw: &str) -> &'static str {
    if raw == "compact" {
        "compact"
    } else {
        "standard"
    }
}

struct DeskPrefsState {
    path: PathBuf,
    prefs: Mutex<DeskPrefs>,
}

impl DeskPrefsState {
    fn new(path: PathBuf) -> Self {
        let mut prefs = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<DeskPrefs>(&raw).ok())
            .unwrap_or_default();
        prefs.header = normalize_header(&prefs.header).to_owned();
        Self {
            path,
            prefs: Mutex::new(prefs),
        }
    }

    fn header(&self) -> String {
        self.prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .header
            .clone()
    }

    fn set_header(&self, style: &str) -> String {
        let normalized = normalize_header(style).to_owned();
        let snapshot = {
            let mut guard = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            guard.header = normalized.clone();
            guard.clone()
        };
        save_json(&self.path, &snapshot);
        normalized
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct WindowBounds {
    x: Option<i32>,
    y: Option<i32>,
    width: u32,
    height: u32,
    maximized: Option<bool>,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct WindowSizeSnapshot {
    width: u32,
    height: u32,
    default_width: u32,
    default_height: u32,
    maximized: bool,
    is_default: bool,
}

struct WindowGeometry {
    bounds_path: PathBuf,
    default_size: (u32, u32),
    min_size: (u32, u32),
    max_size: (u32, u32),
    ready: AtomicBool,
    dirty: AtomicBool,
    save_deadline: Mutex<Option<Instant>>,
    bounds: Mutex<WindowBounds>,
}

impl WindowGeometry {
    fn new(bounds_path: PathBuf, config: &tauri::utils::config::WindowConfig) -> Self {
        let default_size = (config.width as u32, config.height as u32);
        let min_size = (
            config.min_width.unwrap_or_default() as u32,
            config.min_height.unwrap_or_default() as u32,
        );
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
            default_size,
            min_size,
            max_size,
            ready: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            save_deadline: Mutex::new(None),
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
        let primary_work = window
            .primary_monitor()
            .ok()
            .flatten()
            .map(monitor_to_work_rect);
        kit::window::compute_restore(
            kit::window::Bounds {
                x: saved.x,
                y: saved.y,
                width: saved.width,
                height: saved.height,
                maximized: saved.maximized.unwrap_or(false),
            },
            &monitors,
            primary_work,
            self.min_size,
        )
    }

    fn current_size(&self, work: Option<kit::window::Rect>) -> WindowSizeSnapshot {
        let guard = self.bounds.lock().unwrap_or_else(|e| e.into_inner());
        let maximized = guard.maximized.unwrap_or(false);
        let default = work.map_or(self.default_size, |area| {
            let rect = kit::window::center_in_work(self.default_size, area);
            (rect.width, rect.height)
        });
        WindowSizeSnapshot {
            width: guard.width,
            height: guard.height,
            default_width: self.default_size.0,
            default_height: self.default_size.1,
            maximized,
            is_default: !maximized
                && kit::window::is_default_size(guard.width, guard.height, default),
        }
    }

    fn schedule_save(&self, app: &tauri::AppHandle) {
        self.dirty.store(true, Ordering::Release);
        let next_deadline = Instant::now() + Duration::from_millis(300);
        let should_spawn = {
            let mut deadline = self.save_deadline.lock().unwrap_or_else(|e| e.into_inner());
            let idle = deadline.is_none();
            *deadline = Some(next_deadline);
            idle
        };
        if !should_spawn {
            return;
        }
        let app_handle = app.clone();
        let _ = std::thread::Builder::new()
            .name("window-bounds-save".into())
            .spawn(move || {
                loop {
                    let Some(geometry) = app_handle.try_state::<WindowGeometry>() else {
                        return;
                    };
                    let remaining = {
                        let mut deadline = geometry
                            .save_deadline
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        match *deadline {
                            Some(at) => match at.checked_duration_since(Instant::now()) {
                                Some(wait) if !wait.is_zero() => Some(wait),
                                _ => {
                                    *deadline = None;
                                    None
                                }
                            },
                            None => return,
                        }
                    };
                    if let Some(wait) = remaining {
                        std::thread::sleep(wait);
                    } else {
                        geometry.save_if_dirty();
                        return;
                    }
                }
            });
    }

    fn record_size(&self, app: &tauri::AppHandle, width: u32, height: u32, maximized: bool) {
        if let Ok(mut guard) = self.bounds.lock() {
            guard.maximized = Some(maximized);
            if !maximized && kit::window::is_valid_size(width, height, self.min_size, self.max_size)
            {
                guard.width = width;
                guard.height = height;
            }
        }
        self.schedule_save(app);
    }

    fn record_maximized(&self, app: &tauri::AppHandle, maximized: bool) {
        if let Ok(mut guard) = self.bounds.lock() {
            guard.maximized = Some(maximized);
        }
        self.schedule_save(app);
    }

    fn record_position(&self, app: &tauri::AppHandle, x: i32, y: i32) {
        if let Ok(mut guard) = self.bounds.lock() {
            guard.x = Some(x);
            guard.y = Some(y);
        }
        self.schedule_save(app);
    }

    fn reset_centered_bounds(&self, window: &tauri::WebviewWindow) -> kit::window::Rect {
        let work = window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| window.primary_monitor().ok().flatten())
            .map(monitor_to_work_rect)
            .unwrap_or(kit::window::Rect {
                x: 0,
                y: 0,
                width: 1440,
                height: 900,
            });
        let centered = kit::window::center_in_work(self.default_size, work);
        self.set_bounds(centered, false);
        self.save_now();
        centered
    }

    fn set_bounds(&self, rect: kit::window::Rect, maximized: bool) {
        *self.bounds.lock().unwrap_or_else(|e| e.into_inner()) = WindowBounds {
            x: Some(rect.x),
            y: Some(rect.y),
            width: rect.width,
            height: rect.height,
            maximized: Some(maximized),
        };
    }

    fn save_now(&self) {
        self.dirty.store(false, Ordering::Release);
        let snapshot = *self.bounds.lock().unwrap_or_else(|e| e.into_inner());
        save_json(&self.bounds_path, &snapshot);
    }

    fn save_if_dirty(&self) {
        if self.dirty.swap(false, Ordering::AcqRel) {
            let snapshot = *self.bounds.lock().unwrap_or_else(|e| e.into_inner());
            save_json(&self.bounds_path, &snapshot);
        }
    }
}

fn save_json<T: Serialize>(path: &std::path::Path, value: &T) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(value) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::write(path, &bytes);
        }
    }
}

fn monitor_to_work_rect(monitor: tauri::Monitor) -> kit::window::Rect {
    let scale = monitor.scale_factor().max(0.5);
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

fn platform_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(windows)]
    {
        "windows"
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "linux"
    }
}

#[derive(Clone, Serialize)]
struct DeskSnapshot {
    header: String,
    platform: &'static str,
    current_version: String,
    window_size: WindowSizeSnapshot,
}

#[tauri::command]
fn get_desk_state(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    geometry: tauri::State<'_, WindowGeometry>,
    prefs: tauri::State<'_, DeskPrefsState>,
) -> DeskSnapshot {
    DeskSnapshot {
        header: prefs.header(),
        platform: platform_name(),
        current_version: app.package_info().version.to_string(),
        window_size: geometry.current_size(
            window
                .current_monitor()
                .ok()
                .flatten()
                .map(monitor_to_work_rect),
        ),
    }
}

#[tauri::command]
async fn set_header(
    app: tauri::AppHandle,
    prefs: tauri::State<'_, DeskPrefsState>,
    style: String,
) -> Result<String, String> {
    let normalized = prefs.set_header(&style);
    #[cfg(target_os = "macos")]
    {
        let compact = normalized == "compact";
        let app_clone = app.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        app.run_on_main_thread(move || {
            let res = if let Some(win) = app_clone.get_webview_window("settings") {
                kit::macos::unified_with_options(&win, "io.insen.settings.titlebar", compact)
                    .map_err(|e| e.to_string())
            } else {
                Ok(())
            };
            let _ = tx.send(res);
        })
        .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(normalized)
}

#[tauri::command]
async fn reset_window(
    app: tauri::AppHandle,
    geometry: tauri::State<'_, WindowGeometry>,
) -> Result<WindowSizeSnapshot, String> {
    let Some(window) = app.get_webview_window("settings") else {
        return Err("设置窗口不存在".to_owned());
    };
    let centered = geometry.reset_centered_bounds(&window);
    geometry.ready.store(false, Ordering::SeqCst);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let win_for_main = window.clone();
    app.run_on_main_thread(move || {
        if win_for_main.is_maximized().unwrap_or(false) {
            let _ = win_for_main.unmaximize();
        }
        let _ = win_for_main.set_size(Size::Logical(LogicalSize::new(
            f64::from(centered.width),
            f64::from(centered.height),
        )));
        let _ = win_for_main.set_position(Position::Logical(LogicalPosition::new(
            f64::from(centered.x),
            f64::from(centered.y),
        )));
        #[cfg(target_os = "macos")]
        kit::macos::refresh(&win_for_main);
        let _ = tx.send(());
    })
    .map_err(|e| e.to_string())?;
    let _ = rx.recv();
    geometry.ready.store(true, Ordering::SeqCst);
    let snap = geometry.current_size(
        window
            .current_monitor()
            .ok()
            .flatten()
            .map(monitor_to_work_rect),
    );
    let _ = app.emit("window-size-changed", snap);
    Ok(snap)
}

fn is_allowed_repo_url(url: &str) -> bool {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://github.com/Hxgh/insen") else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/')
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !is_allowed_repo_url(&url) {
        return Err("仅支持打开应声仓库页面".to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        kit::macos::open_url(&url)
    }
    #[cfg(windows)]
    {
        kit::windows::open_url(&url)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Err("当前平台不支持打开外部链接".to_owned())
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Serialize)]
struct StreamStateEvent {
    active: bool,
    error: Option<String>,
}

#[cfg(target_os = "macos")]
static STREAM_STARTED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
#[tauri::command]
fn start_status_stream(app: tauri::AppHandle) {
    if STREAM_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("core-status-stream".into())
        .spawn(move || {
            let dir = default_dir();
            let mut backoff_ms = 300u64;
            loop {
                let mut delivered = false;
                let res = ipc::subscribe(&dir, |status| {
                    if !delivered {
                        delivered = true;
                        let _ = app.emit(
                            "core-stream-state",
                            StreamStateEvent {
                                active: true,
                                error: None,
                            },
                        );
                    }
                    let _ = app.emit("core-status", &status);
                });
                if let Err(err) = res {
                    let _ = app.emit(
                        "core-stream-state",
                        StreamStateEvent {
                            active: false,
                            error: Some(err.clone()),
                        },
                    );
                    if err == "应声暂未支持状态推送" {
                        // Older resident core without Subscribe support: let the
                        // frontend fall back to polling cleanly.
                        break;
                    }
                }
                backoff_ms = if delivered {
                    300
                } else {
                    (backoff_ms * 2).min(1500)
                };
                std::thread::sleep(Duration::from_millis(backoff_ms));
            }
        });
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

#[derive(Deserialize)]
struct SnapRectArg {
    visible: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[tauri::command]
fn sync_snap_button(window: tauri::WebviewWindow, rect: SnapRectArg) {
    kit::windows::sync_snap_button(
        &window,
        rect.visible,
        rect.x,
        rect.y,
        rect.width,
        rect.height,
    );
}

fn main() {
    let Some(instance) =
        kit::lifecycle::SingleInstance::acquire(&instance_port_file(), SINGLE_INSTANCE_MAGIC)
    else {
        return;
    };

    // loginwindow can restore the nested settings app without the menu bar app.
    #[cfg(target_os = "macos")]
    if launch::restore_background() {
        return;
    }

    let builder = tauri::Builder::default().setup(move |app| {
        let dir = app
            .path()
            .app_local_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("insen-settings"));
        let config = app
            .config()
            .app
            .windows
            .iter()
            .find(|w| w.label == "settings")
            .expect("settings");
        let geometry = WindowGeometry::new(dir.join("window.json"), config);
        let prefs = DeskPrefsState::new(dir.join("desk-prefs.json"));
        let compact_header = prefs.header() == "compact";
        let window = app.get_webview_window("settings").expect("settings");
        let (rect, restore_max) = geometry.compute_restore(&window);
        geometry.set_bounds(rect, restore_max && cfg!(windows));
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
            let _ = kit::macos::unified_with_options(
                &window,
                "io.insen.settings.titlebar",
                compact_header,
            );
            recorder::install(window.clone());
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                update::cleanup_cache(app_handle).await;
            });
        }
        #[cfg(not(target_os = "macos"))]
        let _ = compact_header;
        app.manage(geometry);
        app.manage(prefs);
        let _ = window.show();
        let _ = window.set_focus();
        app.state::<WindowGeometry>()
            .ready
            .store(true, Ordering::SeqCst);

        let app_for_focus = app.handle().clone();
        instance.attach_focus(move || {
            let app_handle = app_for_focus.clone();
            let _ = app_for_focus.run_on_main_thread(move || {
                #[cfg(target_os = "macos")]
                let _ = app_handle.show();
                if let Some(win) = app_handle.get_webview_window("settings") {
                    if win.is_minimized().unwrap_or(false) {
                        let _ = win.unminimize();
                    }
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            });
        });

        Ok(())
    });

    #[cfg(target_os = "macos")]
    let builder =
        builder
            .manage(update::Updater::default())
            .invoke_handler(tauri::generate_handler![
                request,
                start_status_stream,
                launch::start_core,
                get_desk_state,
                set_header,
                reset_window,
                open_url,
                update::get_update_state,
                update::check_update,
                update::download_update,
                update::pause_update,
                update::cancel_update,
                update::open_update,
                driver::check_driver,
                driver::install_driver,
                open_bluetooth,
                recorder::record_shortcut,
                sync_snap_button
            ]);
    #[cfg(windows)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        windows::request,
        get_desk_state,
        set_header,
        reset_window,
        open_url,
        sync_snap_button
    ]);

    builder
        .on_window_event(|window, event| match event {
            WindowEvent::Resized(size) => {
                #[cfg(target_os = "macos")]
                if let Some(wv) = window.app_handle().get_webview_window(window.label()) {
                    kit::macos::refresh(&wv);
                }
                if let Some(geometry) = window.try_state::<WindowGeometry>() {
                    if !geometry.ready.load(Ordering::Relaxed)
                        || !window.is_visible().unwrap_or(false)
                        || window.is_minimized().unwrap_or(false)
                        || window.is_fullscreen().unwrap_or(false)
                    {
                        return;
                    }
                    if window.is_maximized().unwrap_or(false) {
                        geometry.record_maximized(window.app_handle(), true);
                    } else {
                        let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
                        let logical = size.to_logical::<u32>(scale);
                        geometry.record_size(
                            window.app_handle(),
                            logical.width,
                            logical.height,
                            false,
                        );
                    }
                    let work = window
                        .current_monitor()
                        .ok()
                        .flatten()
                        .map(monitor_to_work_rect);
                    let _ = window
                        .app_handle()
                        .emit("window-size-changed", geometry.current_size(work));
                }
            }
            WindowEvent::Moved(pos) => {
                if let Some(geometry) = window.try_state::<WindowGeometry>()
                    && geometry.ready.load(Ordering::Relaxed)
                    && window.is_visible().unwrap_or(false)
                    && !window.is_minimized().unwrap_or(false)
                    && !window.is_maximized().unwrap_or(false)
                    && !window.is_fullscreen().unwrap_or(false)
                {
                    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
                    let logical = pos.to_logical::<i32>(scale);
                    geometry.record_position(window.app_handle(), logical.x, logical.y);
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
                    geometry.save_if_dirty();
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

#[cfg(test)]
mod tests {
    use super::{WindowGeometry, is_allowed_repo_url, kit::window, normalize_header};

    #[test]
    fn settings_defaults_fit_the_display_and_preserve_custom_sizes() {
        for raw in [
            include_str!("../tauri.conf.json"),
            include_str!("../tauri.windows.conf.json"),
        ] {
            let config: serde_json::Value = serde_json::from_str(raw).unwrap();
            let settings = serde_json::from_value(config["app"]["windows"][0].clone()).unwrap();
            let geometry = WindowGeometry::new(Default::default(), &settings);
            assert_eq!(geometry.default_size, (800, 720));
            assert!(geometry.current_size(None).is_default);
            let work = window::Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 680,
            };
            let fitted = window::center_in_work(geometry.default_size, work);
            geometry.set_bounds(fitted, false);
            let snap = geometry.current_size(Some(work));
            assert_eq!((snap.width, snap.height), (800, 680));
            assert!(snap.is_default);
            geometry.set_bounds(
                window::Rect {
                    width: 550,
                    height: 630,
                    ..fitted
                },
                false,
            );
            assert!(!geometry.current_size(Some(work)).is_default);
        }
    }

    #[test]
    fn url_whitelist_only_accepts_repo_prefix() {
        assert!(is_allowed_repo_url("https://github.com/Hxgh/insen"));
        assert!(is_allowed_repo_url(
            "https://github.com/Hxgh/insen/releases"
        ));
        assert!(is_allowed_repo_url(
            "https://github.com/Hxgh/insen/releases/tag/v0.3.3"
        ));
        assert!(!is_allowed_repo_url(
            "https://github.com/Hxgh/insen.evil.com"
        ));
        assert!(!is_allowed_repo_url("https://github.com/other/repo"));
        assert!(!is_allowed_repo_url("http://github.com/Hxgh/insen"));
        assert!(!is_allowed_repo_url("https://github.com/Hxgh/insen\n"));
    }

    #[test]
    fn header_style_normalizes_to_standard_or_compact() {
        assert_eq!(normalize_header("compact"), "compact");
        assert_eq!(normalize_header("standard"), "standard");
        assert_eq!(normalize_header("unknown"), "standard");
    }
}
