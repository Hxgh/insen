#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(local) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(local);
    }
    path.to_path_buf()
}

pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if (!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
        || trimmed.chars().any(char::is_control)
    {
        return Err("Only clean http/https URLs are supported".to_owned());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let status = std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("rundll32 exited with status {:?}", status.code()))
        }
    }
    #[cfg(not(windows))]
    Err("Not on Windows".to_owned())
}

pub fn configure_webview(window: &tauri::WebviewWindow) {
    #[cfg(not(windows))]
    let _ = window;
    #[cfg(windows)]
    {
        snap_impl::install(window);
        let _ = window.with_webview(|wv| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2Settings3, ICoreWebView2Settings6,
            };
            use windows_core::Interface;

            let controller = wv.controller();
            let Ok(core) = controller.CoreWebView2() else {
                return;
            };
            let Ok(settings) = core.Settings() else {
                return;
            };
            #[cfg(not(debug_assertions))]
            let _ = settings.SetAreDefaultContextMenusEnabled(false);
            let _ = settings.SetIsZoomControlEnabled(false);
            let _ = settings.SetIsBuiltInErrorPageEnabled(false);
            if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
            }
            if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
                let _ = s6.SetIsSwipeNavigationEnabled(false);
            }
        });
    }
}

pub fn sync_snap_button(
    window: &tauri::WebviewWindow,
    visible: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    #[cfg(not(windows))]
    let _ = (window, visible, x, y, width, height);
    #[cfg(windows)]
    snap_impl::sync_rect(window, visible, x, y, width, height);
}

#[cfg(windows)]
pub fn run_key_enabled(value_name: &str) -> bool {
    let Some(raw) = run_key::read_value(value_name) else {
        return false;
    };
    let Some(exe) = run_key::extract_exe(&raw) else {
        return false;
    };
    let clean = strip_verbatim_prefix(Path::new(&exe));
    !clean.as_os_str().is_empty() && clean.exists()
}

#[cfg(not(windows))]
pub fn run_key_enabled(_value_name: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn set_run_key(
    value_name: &str,
    program: &Path,
    args: &[&str],
    enabled: bool,
) -> Result<bool, String> {
    if !enabled {
        run_key::delete_value(value_name)?;
        return Ok(run_key_enabled(value_name));
    }
    let clean = strip_verbatim_prefix(program);
    let raw = clean.to_string_lossy();
    if raw.is_empty() || !clean.exists() || raw.contains("/target/") || raw.contains("\\target\\") {
        return Err("Refusing to register non-installed executable for autostart".to_owned());
    }
    let mut cmd = format!("\"{}\"", raw);
    for arg in args {
        cmd.push(' ');
        if arg.contains(' ') {
            cmd.push('"');
            cmd.push_str(arg);
            cmd.push('"');
        } else {
            cmd.push_str(arg);
        }
    }
    run_key::write_value(value_name, &cmd)?;
    Ok(run_key_enabled(value_name))
}

#[cfg(not(windows))]
pub fn set_run_key(
    _value_name: &str,
    _program: &Path,
    _args: &[&str],
    _enabled: bool,
) -> Result<bool, String> {
    Err("Not on Windows".to_owned())
}

#[cfg(windows)]
pub fn reconcile_run_key(
    value_name: &str,
    desired: bool,
    program: Option<&Path>,
    args: &[&str],
) -> bool {
    if !desired {
        let _ = set_run_key(value_name, Path::new(""), args, false);
        return run_key_enabled(value_name);
    }
    if let Some(prog) = program {
        let _ = set_run_key(value_name, prog, args, true);
    }
    run_key_enabled(value_name)
}

#[cfg(not(windows))]
pub fn reconcile_run_key(
    _value_name: &str,
    _desired: bool,
    _program: Option<&Path>,
    _args: &[&str],
) -> bool {
    false
}

/// Returns true when Windows taskbar uses the light system theme.
#[cfg(windows)]
pub fn taskbar_is_light() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};

    let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "SystemUsesLightTheme\0".encode_utf16().collect();
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    err == 0 && data != 0
}

#[cfg(not(windows))]
pub fn taskbar_is_light() -> bool {
    false
}

/// Returns the taskbar monitor small-icon pixel size clamped to 16..=64 for Windows tray rendering.
#[cfg(windows)]
pub fn tray_icon_size() -> usize {
    use windows_sys::Win32::UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{FindWindowW, GetSystemMetrics, SM_CXSMICON},
    };

    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let raw = unsafe {
        let tray = FindWindowW(class.as_ptr(), std::ptr::null());
        let dpi = if tray.is_null() {
            0
        } else {
            GetDpiForWindow(tray)
        };
        if dpi > 0 {
            GetSystemMetricsForDpi(SM_CXSMICON, dpi)
        } else {
            GetSystemMetrics(SM_CXSMICON)
        }
    };
    if raw <= 0 {
        32
    } else {
        (raw as usize).clamp(16, 64)
    }
}

#[cfg(not(windows))]
pub fn tray_icon_size() -> usize {
    32
}

/// True when an RGBA buffer has visible pixels and every visible pixel is pure black (`#000000`).
pub fn is_monochrome_black_rgba(rgba: &[u8]) -> bool {
    if rgba.is_empty() || !rgba.len().is_multiple_of(4) {
        return false;
    }
    let mut saw_visible = false;
    for px in rgba.chunks_exact(4) {
        if px[3] > 0 {
            saw_visible = true;
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                return false;
            }
        }
    }
    saw_visible
}

/// Area-resamples a monochrome template RGBA mask and tints it for the taskbar theme.
pub fn tint_tray_template(
    rgba: &[u8],
    width: u32,
    height: u32,
    light_taskbar: bool,
    target_size: usize,
) -> Vec<u8> {
    let sz = target_size.clamp(16, 64);
    let mut out = vec![0u8; sz * sz * 4];
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return out;
    }
    let rgb = if light_taskbar {
        [17u8, 19u8, 21u8]
    } else {
        [248u8, 250u8, 252u8]
    };
    let sw = width as f32;
    let sh = height as f32;
    let scale_x = sw / sz as f32;
    let scale_y = sh / sz as f32;
    let cell_area = scale_x * scale_y;
    for dy in 0..sz {
        let sy0 = dy as f32 * scale_y;
        let sy1 = sy0 + scale_y;
        let iy0 = sy0.floor() as usize;
        let iy1 = (sy1.ceil() as usize).min(height as usize);
        for dx in 0..sz {
            let sx0 = dx as f32 * scale_x;
            let sx1 = sx0 + scale_x;
            let ix0 = sx0.floor() as usize;
            let ix1 = (sx1.ceil() as usize).min(width as usize);
            let mut sum = 0.0f32;
            for sy in iy0..iy1 {
                let oy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                let row_off = sy * width as usize;
                for sx in ix0..ix1 {
                    let ox = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let a = rgba[(row_off + sx) * 4 + 3] as f32;
                    sum += a * ox * oy;
                }
            }
            let a = (sum / cell_area).round().clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            let i = (dy * sz + dx) * 4;
            out[i] = rgb[0];
            out[i + 1] = rgb[1];
            out[i + 2] = rgb[2];
            out[i + 3] = a;
        }
    }
    out
}

/// Registers a callback invoked when Windows taskbar theme or display metrics change.
#[cfg(windows)]
pub fn watch_taskbar_theme<F: Fn() + Send + 'static>(on_change: F) {
    tray_theme_watch::register(Box::new(on_change));
}

#[cfg(not(windows))]
pub fn watch_taskbar_theme<F: Fn() + Send + 'static>(_on_change: F) {}

#[cfg(windows)]
mod tray_theme_watch {
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
        TranslateMessage, WM_DISPLAYCHANGE, WM_SETTINGCHANGE, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    type Callback = Box<dyn Fn() + Send>;

    struct WatchState {
        last: (bool, usize),
        callbacks: Vec<Callback>,
    }

    fn state() -> &'static Mutex<WatchState> {
        static STATE: OnceLock<Mutex<WatchState>> = OnceLock::new();
        STATE.get_or_init(|| {
            Mutex::new(WatchState {
                last: (super::taskbar_is_light(), super::tray_icon_size()),
                callbacks: Vec::new(),
            })
        })
    }

    pub(super) fn register(callback: Callback) {
        static STARTED: OnceLock<()> = OnceLock::new();
        if let Ok(mut guard) = state().lock() {
            guard.callbacks.push(callback);
        }
        STARTED.get_or_init(|| {
            let _ = std::thread::Builder::new()
                .name("kit-tray-theme".to_owned())
                .spawn(run_loop);
        });
    }

    fn is_immersive_color_change(lparam: LPARAM) -> bool {
        if lparam == 0 {
            return true;
        }
        let target: &[u8] = b"immersivecolorset";
        let ptr = lparam as *const u16;
        for (i, &expected) in target.iter().enumerate() {
            let ch = unsafe { *ptr.add(i) };
            if ch == 0 || ch > 0x7f || (ch as u8).to_ascii_lowercase() != expected {
                return false;
            }
        }
        unsafe { *ptr.add(target.len()) == 0 }
    }

    fn notify_if_changed() {
        let current = (super::taskbar_is_light(), super::tray_icon_size());
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if guard.last == current {
            return;
        }
        guard.last = current;
        for cb in &guard.callbacks {
            cb();
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SETTINGCHANGE if is_immersive_color_change(lparam) => {
                notify_if_changed();
            }
            WM_DISPLAYCHANGE => {
                notify_if_changed();
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn run_loop() {
        let class_name: Vec<u16> = "TauriKitTrayThemeWatcher\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: std::ptr::null_mut(),
            lpszClassName: class_name.as_ptr(),
            ..WNDCLASSW::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(windows)]
mod run_key {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const ERROR_FILE_NOT_FOUND: u32 = 2;

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub(super) fn read_value(name: &str) -> Option<String> {
        let subkey = wide_nul(RUN_SUBKEY);
        let val_name = wide_nul(name);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc != 0 || hkey.is_null() {
            return None;
        }
        let mut ty: u32 = 0;
        let mut bytes: u32 = 0;
        let query_len = unsafe {
            RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null(),
                &mut ty,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if query_len != 0 || ty != REG_SZ || bytes < 2 {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        let query_val = unsafe {
            RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null(),
                &mut ty,
                buf.as_mut_ptr() as *mut u8,
                &mut bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if query_val != 0 || ty != REG_SZ {
            return None;
        }
        let words = (bytes as usize) / 2;
        let trimmed = &buf[..words.min(buf.len())];
        let end = trimmed
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(trimmed.len());
        Some(String::from_utf16_lossy(&trimmed[..end]))
    }

    pub(super) fn write_value(name: &str, value: &str) -> Result<(), String> {
        let subkey = wide_nul(RUN_SUBKEY);
        let val_name = wide_nul(name);
        let data = wide_nul(value);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != 0 || hkey.is_null() {
            return Err(format!("RegOpenKeyExW failed with error {rc}"));
        }
        let bytes = (data.len() * 2) as u32;
        let write_rc = unsafe {
            RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if write_rc == 0 {
            Ok(())
        } else {
            Err(format!("RegSetValueExW failed with error {write_rc}"))
        }
    }

    pub(super) fn delete_value(name: &str) -> Result<(), String> {
        let subkey = wide_nul(RUN_SUBKEY);
        let val_name = wide_nul(name);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if rc != 0 || hkey.is_null() {
            return Err(format!("RegOpenKeyExW failed with error {rc}"));
        }
        let del_rc = unsafe { RegDeleteValueW(hkey, val_name.as_ptr()) };
        unsafe { RegCloseKey(hkey) };
        if del_rc == 0 || del_rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("RegDeleteValueW failed with error {del_rc}"))
        }
    }

    pub(super) fn extract_exe(cmd: &str) -> Option<String> {
        let trimmed = cmd.trim();
        if let Some(after_quote) = trimmed.strip_prefix('"') {
            return after_quote.split('"').next().map(str::to_owned);
        }
        trimmed.split_whitespace().next().map(str::to_owned)
    }
}

#[cfg(windows)]
mod snap_impl {
    use serde::Serialize;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    use tauri::{Emitter, Manager};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        IsWindowEnabled, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, HTMAXBUTTON, HTTRANSPARENT, IsIconic, IsWindowVisible, IsZoomed,
        SW_MAXIMIZE, SW_RESTORE, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED, WM_NCDESTROY,
        WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE,
        WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN,
    };
    use windows_sys::core::BOOL;

    const TOP_SUBCLASS_ID: usize = 0x544B_534E;
    const CHILD_SUBCLASS_ID: usize = 0x544B_4348;

    #[derive(Clone, Copy, Default)]
    struct SnapInner {
        visible: bool,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        hover: bool,
        active: bool,
        installed: bool,
    }

    struct SnapState {
        app: tauri::AppHandle,
        label: String,
        inner: Mutex<SnapInner>,
    }

    #[derive(Clone, Copy, Serialize)]
    struct WinMaxState {
        hover: bool,
        active: bool,
    }

    fn registry() -> &'static Mutex<HashMap<isize, Arc<SnapState>>> {
        static MAP: OnceLock<Mutex<HashMap<isize, Arc<SnapState>>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn install(window: &tauri::WebviewWindow) {
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        let raw_hwnd = hwnd.0 as HWND;
        let key = raw_hwnd as isize;
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        let state = map
            .entry(key)
            .or_insert_with(|| {
                Arc::new(SnapState {
                    app: window.app_handle().clone(),
                    label: window.label().to_owned(),
                    inner: Mutex::new(SnapInner::default()),
                })
            })
            .clone();
        drop(map);

        let mut inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.installed {
            unsafe {
                let _ = SetWindowSubclass(raw_hwnd, Some(top_proc), TOP_SUBCLASS_ID, 0);
            }
            inner.installed = true;
        }
        drop(inner);
        attach_children(raw_hwnd);
    }

    fn lookup_state(hwnd: HWND) -> Option<Arc<SnapState>> {
        registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(hwnd as isize))
            .cloned()
    }

    pub(super) fn sync_rect(
        window: &tauri::WebviewWindow,
        visible: bool,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) {
        install(window);
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        let raw_hwnd = hwnd.0 as HWND;
        attach_children(raw_hwnd);

        let Some(state) = lookup_state(raw_hwnd) else {
            return;
        };
        let mut emit_clear = false;
        if let Ok(mut inner) = state.inner.lock() {
            inner.visible = visible && width > 0 && height > 0;
            inner.x = x;
            inner.y = y;
            inner.width = width;
            inner.height = height;
            if !inner.visible && (inner.hover || inner.active) {
                inner.hover = false;
                inner.active = false;
                emit_clear = true;
            }
        }
        if emit_clear {
            emit_state(&state, false, false);
        }
    }

    fn attach_children(top_hwnd: HWND) {
        unsafe extern "system" fn enum_proc(child: HWND, lparam: LPARAM) -> BOOL {
            unsafe {
                let _ =
                    SetWindowSubclass(child, Some(child_proc), CHILD_SUBCLASS_ID, lparam as usize);
            }
            1
        }
        unsafe {
            let _ = EnumChildWindows(top_hwnd, Some(enum_proc), top_hwnd as LPARAM);
        }
    }

    fn hit_test_snap(top_hwnd: HWND, lparam: LPARAM) -> bool {
        if unsafe {
            IsWindowEnabled(top_hwnd) == 0
                || IsWindowVisible(top_hwnd) == 0
                || IsIconic(top_hwnd) != 0
        } {
            return false;
        }
        let cx = (lparam & 0xFFFF) as i16 as i32;
        let cy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let mut pt = POINT { x: cx, y: cy };
        if unsafe { ScreenToClient(top_hwnd, &mut pt) } == 0 {
            return false;
        }
        let state = {
            let map = registry().lock().unwrap_or_else(|e| e.into_inner());
            map.get(&(top_hwnd as isize)).cloned()
        };
        let Some(state) = state else {
            return false;
        };
        let Ok(inner) = state.inner.lock() else {
            return false;
        };
        if !inner.visible || inner.width <= 0 || inner.height <= 0 {
            return false;
        }
        let top_inset = if unsafe { IsZoomed(top_hwnd) } != 0 {
            0
        } else {
            3.min((inner.height - 1).max(0))
        };
        pt.x >= inner.x
            && pt.x < inner.x + inner.width
            && pt.y >= inner.y + top_inset
            && pt.y < inner.y + inner.height
    }

    fn emit_state(state: &SnapState, hover: bool, active: bool) {
        let _ = state
            .app
            .emit_to(&state.label, "win-max-state", WinMaxState { hover, active });
    }

    unsafe extern "system" fn child_proc(
        hwnd: HWND,
        umsg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid: usize,
        dwrefdata: usize,
    ) -> LRESULT {
        if umsg == WM_NCHITTEST && dwrefdata != 0 {
            let top_hwnd = dwrefdata as HWND;
            if hit_test_snap(top_hwnd, lparam) {
                return HTTRANSPARENT as LRESULT;
            }
        }
        unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
    }

    unsafe extern "system" fn top_proc(
        hwnd: HWND,
        umsg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid: usize,
        _dwrefdata: usize,
    ) -> LRESULT {
        match umsg {
            WM_NCDESTROY => {
                let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
                map.remove(&(hwnd as isize));
            }
            WM_NCHITTEST => {
                if hit_test_snap(hwnd, lparam) {
                    return HTMAXBUTTON as LRESULT;
                }
            }
            WM_NCMOUSEMOVE => {
                let on_max = wparam as u32 == HTMAXBUTTON;
                if let Some(state) = lookup_state(hwnd) {
                    let changed = match state.inner.lock() {
                        Ok(mut inner) if inner.hover != on_max => {
                            inner.hover = on_max;
                            Some((inner.hover, inner.active))
                        }
                        _ => None,
                    };
                    if on_max {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_NONCLIENT | TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                    }
                    if let Some((hover, active)) = changed {
                        emit_state(&state, hover, active);
                    }
                }
            }
            WM_NCLBUTTONDOWN => {
                if wparam as u32 == HTMAXBUTTON {
                    if let Some(state) = lookup_state(hwnd) {
                        if let Ok(mut inner) = state.inner.lock() {
                            inner.hover = true;
                            inner.active = true;
                        }
                        emit_state(&state, true, true);
                    }
                    return 0;
                }
            }
            WM_NCLBUTTONDBLCLK => {
                if wparam as u32 == HTMAXBUTTON {
                    return 0;
                }
            }
            WM_NCLBUTTONUP => {
                let on_max = wparam as u32 == HTMAXBUTTON;
                if let Some(state) = lookup_state(hwnd) {
                    let mut was_active = false;
                    if let Ok(mut inner) = state.inner.lock() {
                        was_active = inner.active;
                        inner.active = false;
                        inner.hover = on_max;
                    }
                    if was_active {
                        emit_state(&state, on_max, false);
                        if on_max {
                            unsafe {
                                let cmd = if IsZoomed(hwnd) != 0 {
                                    SW_RESTORE
                                } else {
                                    SW_MAXIMIZE
                                };
                                let _ = ShowWindow(hwnd, cmd);
                            }
                            return 0;
                        }
                    }
                }
            }
            WM_NCMOUSELEAVE | WM_CAPTURECHANGED | WM_NCRBUTTONDOWN => {
                clear_state(hwnd);
            }
            WM_ACTIVATE => {
                if (wparam & 0xFFFF) == 0 {
                    clear_state(hwnd);
                }
            }
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
    }

    fn clear_state(hwnd: HWND) {
        let Some(state) = lookup_state(hwnd) else {
            return;
        };
        let emit_clear = match state.inner.lock() {
            Ok(mut inner) if inner.hover || inner.active => {
                inner.hover = false;
                inner.active = false;
                true
            }
            _ => false,
        };
        if emit_clear {
            emit_state(&state, false, false);
        }
    }
}
