#[cfg(target_os = "macos")]
unsafe fn strip_titlebar_overlays(ns_window: &objc2_app_kit::NSWindow) {
    use objc2::ClassType;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSControl, NSWindowButton};
    use objc2_foundation::NSObjectProtocol;

    let Some(close_btn) = ns_window.standardWindowButton(NSWindowButton::CloseButton) else {
        return;
    };
    let Some(titlebar_view) = (unsafe { close_btn.superview() }) else {
        return;
    };
    for sub in titlebar_view.subviews().iter() {
        if !sub.isKindOfClass(NSControl::class()) {
            sub.setHidden(true);
        }
    }
    let Some(container) = (unsafe { titlebar_view.superview() }) else {
        return;
    };
    for sub in container.subviews().iter() {
        if !std::ptr::eq(Retained::as_ptr(&sub), Retained::as_ptr(&titlebar_view)) {
            sub.setHidden(true);
        }
    }
}

#[allow(dead_code)]
pub fn unified(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    unified_with_options(window, "tauri-kit.unified-toolbar", false)
}

#[allow(dead_code)]
pub fn unified_compact(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    unified_with_options(window, "tauri-kit.unified-toolbar", true)
}

#[allow(dead_code)]
pub fn unified_with_id(window: &tauri::WebviewWindow, toolbar_id: &str) -> tauri::Result<()> {
    unified_with_options(window, toolbar_id, false)
}

pub fn unified_with_options(
    window: &tauri::WebviewWindow,
    toolbar_id: &str,
    compact: bool,
) -> tauri::Result<()> {
    #[cfg(not(target_os = "macos"))]
    let _ = (window, toolbar_id, compact);
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadOnly;
        use objc2_app_kit::{
            NSTitlebarSeparatorStyle, NSToolbar, NSWindow, NSWindowTitleVisibility,
            NSWindowToolbarStyle,
        };
        use objc2_foundation::{MainThreadMarker, NSString};

        let ptr = window.ns_window()?;
        if ptr.is_null() {
            return Ok(());
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return Ok(());
        };
        unsafe {
            let ns_window = &*(ptr as *const NSWindow);
            let empty = NSString::from_str("");
            ns_window.setTitle(&empty);
            ns_window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            ns_window.setTitlebarAppearsTransparent(true);
            ns_window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
            ns_window.setMovable(true);

            if ns_window.toolbar().is_none() {
                let id = NSString::from_str(toolbar_id);
                let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), &id);
                #[allow(deprecated)]
                toolbar.setShowsBaselineSeparator(false);
                ns_window.setToolbar(Some(&toolbar));
            }
            ns_window.setToolbarStyle(if compact {
                NSWindowToolbarStyle::UnifiedCompact
            } else {
                NSWindowToolbarStyle::Unified
            });
            strip_titlebar_overlays(ns_window);
        }
    }
    Ok(())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn refresh(window: &tauri::WebviewWindow) {
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindow;
        use objc2_foundation::MainThreadMarker;

        let Ok(ptr) = window.ns_window() else {
            return;
        };
        if ptr.is_null() || MainThreadMarker::new().is_none() {
            return;
        }
        unsafe {
            strip_titlebar_overlays(&*(ptr as *const NSWindow));
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") && !trimmed.starts_with("http://") {
        return Err("Only http/https URLs are supported".to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("/usr/bin/open")
            .arg("--")
            .arg(trimmed)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("open exited with status {:?}", status.code()))
        }
    }
    #[cfg(not(target_os = "macos"))]
    Err("Not on macOS".to_owned())
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    Available,
    Conflict,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeDetail {
    Available,
    Conflict {
        source: &'static str,
        reason: Option<String>,
    },
    Unavailable,
}

#[allow(dead_code)]
pub fn probe_hotkey_conflict(canonical: &str) -> ProbeOutcome {
    match probe_hotkey_detail(canonical) {
        ProbeDetail::Available => ProbeOutcome::Available,
        ProbeDetail::Conflict { .. } => ProbeOutcome::Conflict,
        ProbeDetail::Unavailable => ProbeOutcome::Unavailable,
    }
}

#[cfg(target_os = "macos")]
pub fn probe_hotkey_detail(canonical: &str) -> ProbeDetail {
    carbon_hotkeys::probe(canonical)
}

#[cfg(not(target_os = "macos"))]
pub fn probe_hotkey_detail(_canonical: &str) -> ProbeDetail {
    ProbeDetail::Available
}

#[cfg(target_os = "macos")]
pub fn launch_agent_path(label: &str) -> Result<std::path::PathBuf, String> {
    if label.is_empty() || label.contains('/') || label.contains('\\') || label.contains("..") {
        return Err("Invalid LaunchAgent label".to_owned());
    }
    let home = std::env::var_os("HOME").ok_or_else(|| "HOME is not set".to_owned())?;
    Ok(std::path::PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{label}.plist")))
}

#[cfg(target_os = "macos")]
pub fn launch_agent_enabled(label: &str) -> bool {
    let Ok(path) = launch_agent_path(label) else {
        return false;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Some(run_at_load_pos) = raw.find("<key>RunAtLoad</key>") else {
        return false;
    };
    let after = &raw[run_at_load_pos..];
    let true_pos = after.find("<true/>");
    let false_pos = after.find("<false/>");
    let run_enabled = match (true_pos, false_pos) {
        (Some(t), Some(f)) => t < f,
        (Some(_), None) => true,
        _ => false,
    };
    if !run_enabled {
        return false;
    }
    let Some(pa_pos) = raw.find("<key>ProgramArguments</key>") else {
        return false;
    };
    let after_pa = &raw[pa_pos..];
    let Some(s_start) = after_pa.find("<string>") else {
        return false;
    };
    let rest = &after_pa[s_start + 8..];
    let Some(s_end) = rest.find("</string>") else {
        return false;
    };
    let exe = xml_unescape(&rest[..s_end]);
    std::path::Path::new(&exe).exists()
}

#[cfg(target_os = "macos")]
fn is_valid_mac_bundle_exe(program: &std::path::Path) -> bool {
    let raw = program.to_string_lossy();
    if raw.is_empty()
        || !program.exists()
        || raw.contains("/target/")
        || raw.contains("/Volumes/")
        || raw.contains("/AppTranslocation/")
    {
        return false;
    }
    program
        .parent()
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS"))
        .and_then(|p| p.parent())
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents"))
        .and_then(|p| p.parent())
        .is_some_and(|app| app.extension().and_then(|e| e.to_str()) == Some("app"))
}

#[cfg(target_os = "macos")]
pub fn set_launch_agent(
    label: &str,
    program: &std::path::Path,
    args: &[&str],
    enabled: bool,
) -> Result<bool, String> {
    let plist_path = launch_agent_path(label)?;
    if !enabled {
        match std::fs::remove_file(&plist_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        return Ok(launch_agent_enabled(label));
    }

    if !is_valid_mac_bundle_exe(program) {
        return Err("Refusing to register non-installed executable for autostart".to_owned());
    }
    let raw = program.to_string_lossy();

    if let Some(dir) = plist_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let content = build_plist(label, &raw, args);
    let tmp = plist_path.with_extension("plist.tmp");
    std::fs::write(&tmp, content).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &plist_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(launch_agent_enabled(label))
}

#[cfg(target_os = "macos")]
pub fn reconcile_launch_agent(
    label: &str,
    desired: bool,
    program: Option<&std::path::Path>,
    args: &[&str],
) -> bool {
    if !desired {
        let _ = set_launch_agent(label, std::path::Path::new(""), args, false);
        return launch_agent_enabled(label);
    }
    if let Some(prog) = program {
        let _ = set_launch_agent(label, prog, args, true);
    }
    launch_agent_enabled(label)
}

#[cfg(target_os = "macos")]
fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn xml_unescape(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(target_os = "macos")]
fn build_plist(label: &str, program: &str, args: &[&str]) -> String {
    let mut items = String::new();
    items.push_str("    <string>");
    items.push_str(&xml_escape(program));
    items.push_str("</string>\n");
    for arg in args {
        items.push_str("    <string>");
        items.push_str(&xml_escape(arg));
        items.push_str("</string>\n");
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20\x20<key>Label</key>\n\
         \x20\x20<string>{}</string>\n\
         \x20\x20<key>ProgramArguments</key>\n\
         \x20\x20<array>\n\
         {items}\x20\x20</array>\n\
         \x20\x20<key>RunAtLoad</key>\n\
         \x20\x20<true/>\n\
         \x20\x20<key>KeepAlive</key>\n\
         \x20\x20<false/>\n\
         </dict>\n\
         </plist>\n",
        xml_escape(label)
    )
}

#[cfg(target_os = "macos")]
mod carbon_hotkeys {
    use super::ProbeDetail;
    use std::ffi::{CString, c_void};

    type CFTypeRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFIndex = isize;
    type OSStatus = i32;
    type OptionBits = u32;
    type EventTargetRef = *mut c_void;
    type EventHotKeyRef = *mut c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;

    const CMD_KEY: u32 = 1 << 8;
    const SHIFT_KEY: u32 = 1 << 9;
    const OPTION_KEY: u32 = 1 << 11;
    const CONTROL_KEY: u32 = 1 << 12;
    // Bit 17 is Carbon's Fn modifier in CopySymbolicHotKeys: keep it for regular keys so
    // Globe/Fn+letter shortcuts (e.g. Fn+A/C) don't block bare letters, but mask it out for
    // F-keys and navigation keys where macOS always attaches bit 17 (e.g. Ctrl+F8, F11).
    const FN_KEY: u32 = 1 << 17;
    const STD_MOD_MASK: u32 = CMD_KEY | SHIFT_KEY | OPTION_KEY | CONTROL_KEY;
    const RELEVANT_MOD_MASK: u32 = STD_MOD_MASK | FN_KEY;

    const K_EVENT_HOT_KEY_EXCLUSIVE: OptionBits = 1 << 0;
    const EVENT_HOT_KEY_EXISTS_ERR: OSStatus = -9878;

    #[repr(C, packed(2))]
    #[derive(Copy, Clone)]
    struct EventHotKeyID {
        signature: u32,
        id: u32,
    }

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn CopySymbolicHotKeys(out_hot_keys: *mut CFArrayRef) -> OSStatus;
        fn GetEventDispatcherTarget() -> EventTargetRef;
        fn RegisterEventHotKey(
            in_hot_key_code: u32,
            in_hot_key_modifiers: u32,
            in_hot_key_id: EventHotKeyID,
            in_target: EventTargetRef,
            in_options: OptionBits,
            out_ref: *mut EventHotKeyRef,
        ) -> OSStatus;
        fn UnregisterEventHotKey(in_hot_key: EventHotKeyRef) -> OSStatus;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetTypeID() -> usize;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const i8,
            encoding: u32,
        ) -> CFStringRef;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: CFTypeRef, the_type: isize, value_ptr: *mut i64) -> u8;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFRelease(cf: CFTypeRef);
    }

    struct CfOwned(CFTypeRef);

    impl Drop for CfOwned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_str(name: &str) -> Option<CfOwned> {
        let cstr = CString::new(name).ok()?;
        let ptr = unsafe {
            CFStringCreateWithCString(std::ptr::null(), cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        if ptr.is_null() {
            None
        } else {
            Some(CfOwned(ptr))
        }
    }

    fn parse_carbon_shortcut(canonical: &str) -> Option<(u32, u32)> {
        let mut mods = 0u32;
        let mut scancode: Option<u32> = None;
        for raw in canonical.split('+') {
            let token = raw.trim();
            if token.is_empty() {
                return None;
            }
            match token.to_uppercase().as_str() {
                "CTRL" | "CONTROL" | "⌃" => mods |= CONTROL_KEY,
                "ALT" | "OPTION" | "OPT" | "⌥" => mods |= OPTION_KEY,
                "SHIFT" | "⇧" => mods |= SHIFT_KEY,
                "SUPER" | "CMD" | "COMMAND" | "META" | "⌘" | "COMMANDORCONTROL"
                | "COMMANDORCTRL" | "CMDORCTRL" | "CMDORCONTROL" => {
                    mods |= CMD_KEY;
                }
                _ => {
                    if scancode.is_some() {
                        return None;
                    }
                    scancode = token_to_scancode(token);
                }
            }
        }
        scancode.map(|code| (mods, code))
    }

    pub(super) fn probe(canonical: &str) -> ProbeDetail {
        let Some((mods, code)) = parse_carbon_shortcut(canonical) else {
            return ProbeDetail::Unavailable;
        };
        if let Some(reason) = find_symbolic_hotkey_conflict(code, mods) {
            return ProbeDetail::Conflict {
                source: "system",
                reason: Some(reason),
            };
        }
        let mut hk_ref: EventHotKeyRef = std::ptr::null_mut();
        let rc = unsafe {
            RegisterEventHotKey(
                code,
                mods,
                EventHotKeyID {
                    signature: 0x544B_4954,
                    id: 0x7072_6F62,
                },
                GetEventDispatcherTarget(),
                K_EVENT_HOT_KEY_EXCLUSIVE,
                &mut hk_ref,
            )
        };
        if rc == 0 {
            if !hk_ref.is_null() {
                unsafe {
                    let _ = UnregisterEventHotKey(hk_ref);
                }
            }
            ProbeDetail::Available
        } else if rc == EVENT_HOT_KEY_EXISTS_ERR {
            ProbeDetail::Conflict {
                source: "hotkey",
                reason: None,
            }
        } else {
            ProbeDetail::Unavailable
        }
    }

    unsafe fn cf_bool(val: CFTypeRef, bool_tid: usize, num_tid: usize) -> bool {
        if val.is_null() {
            return false;
        }
        let ty = unsafe { CFGetTypeID(val) };
        if ty == bool_tid {
            return unsafe { CFBooleanGetValue(val) != 0 };
        }
        if ty == num_tid {
            let mut n = 0i64;
            if unsafe { CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, &mut n) } != 0 {
                return n != 0;
            }
        }
        false
    }

    unsafe fn cf_i64(val: CFTypeRef, num_tid: usize) -> Option<i64> {
        if val.is_null() || unsafe { CFGetTypeID(val) } != num_tid {
            return None;
        }
        let mut n = 0i64;
        if unsafe { CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, &mut n) } != 0 {
            Some(n)
        } else {
            None
        }
    }

    fn find_symbolic_hotkey_conflict(scancode: u32, mods: u32) -> Option<String> {
        let mut raw_arr: CFArrayRef = std::ptr::null();
        let rc = unsafe { CopySymbolicHotKeys(&mut raw_arr) };
        if rc != 0 || raw_arr.is_null() {
            return None;
        }
        let _arr_guard = CfOwned(raw_arr);
        let (Some(k_enabled), Some(k_code), Some(k_mods)) = (
            cf_str("kHISymbolicHotKeyEnabled"),
            cf_str("kHISymbolicHotKeyCode"),
            cf_str("kHISymbolicHotKeyModifiers"),
        ) else {
            return None;
        };

        unsafe {
            if CFGetTypeID(raw_arr) != CFArrayGetTypeID() {
                return None;
            }
            let dict_tid = CFDictionaryGetTypeID();
            let bool_tid = CFBooleanGetTypeID();
            let num_tid = CFNumberGetTypeID();

            let count = CFArrayGetCount(raw_arr);
            for i in 0..count {
                let item = CFArrayGetValueAtIndex(raw_arr, i);
                if item.is_null() || CFGetTypeID(item) != dict_tid {
                    continue;
                }
                if !cf_bool(CFDictionaryGetValue(item, k_enabled.0), bool_tid, num_tid) {
                    continue;
                }
                let Some(vk) = cf_i64(CFDictionaryGetValue(item, k_code.0), num_tid) else {
                    continue;
                };
                if !(0..0x100).contains(&vk) || vk as u32 != scancode {
                    continue;
                }
                let Some(raw_mods) = cf_i64(CFDictionaryGetValue(item, k_mods.0), num_tid) else {
                    continue;
                };
                let mask = if is_fn_implicit_scancode(scancode) {
                    STD_MOD_MASK
                } else {
                    RELEVANT_MOD_MASK
                };
                if ((raw_mods as u32) & mask) == (mods & mask) {
                    if scancode == 0x31 && mods == CMD_KEY {
                        return Some("Spotlight".to_owned());
                    }
                    if scancode == 0x31 && mods == (CMD_KEY | OPTION_KEY) {
                        return Some("Finder Search".to_owned());
                    }
                    if matches!(scancode, 0x14 | 0x15 | 0x17) && mods == (CMD_KEY | SHIFT_KEY) {
                        return Some("macOS Screenshot".to_owned());
                    }
                    if scancode == 0x31
                        && (mods == CONTROL_KEY
                            || mods == (CONTROL_KEY | OPTION_KEY)
                            || mods == (CONTROL_KEY | CMD_KEY))
                    {
                        return Some("macOS Input Source".to_owned());
                    }
                    return Some(format!("macOS Symbolic HotKey #{i}"));
                }
            }
        }
        None
    }

    fn is_fn_implicit_scancode(code: u32) -> bool {
        matches!(
            code,
            0x40 | 0x46
                | 0x47
                | 0x4f
                | 0x50
                | 0x5a
                | 0x60..=0x65
                | 0x67
                | 0x69..=0x6b
                | 0x6d
                | 0x6f
                | 0x71..=0x7e
        )
    }

    fn token_to_scancode(token: &str) -> Option<u32> {
        match token.to_uppercase().as_str() {
            "KEYA" | "A" => Some(0x00),
            "KEYS" | "S" => Some(0x01),
            "KEYD" | "D" => Some(0x02),
            "KEYF" | "F" => Some(0x03),
            "KEYH" | "H" => Some(0x04),
            "KEYG" | "G" => Some(0x05),
            "KEYZ" | "Z" => Some(0x06),
            "KEYX" | "X" => Some(0x07),
            "KEYC" | "C" => Some(0x08),
            "KEYV" | "V" => Some(0x09),
            "KEYB" | "B" => Some(0x0b),
            "KEYQ" | "Q" => Some(0x0c),
            "KEYW" | "W" => Some(0x0d),
            "KEYE" | "E" => Some(0x0e),
            "KEYR" | "R" => Some(0x0f),
            "KEYY" | "Y" => Some(0x10),
            "KEYT" | "T" => Some(0x11),
            "DIGIT1" | "1" => Some(0x12),
            "DIGIT2" | "2" => Some(0x13),
            "DIGIT3" | "3" => Some(0x14),
            "DIGIT4" | "4" => Some(0x15),
            "DIGIT6" | "6" => Some(0x16),
            "DIGIT5" | "5" => Some(0x17),
            "EQUAL" | "=" => Some(0x18),
            "DIGIT9" | "9" => Some(0x19),
            "DIGIT7" | "7" => Some(0x1a),
            "MINUS" | "-" => Some(0x1b),
            "DIGIT8" | "8" => Some(0x1c),
            "DIGIT0" | "0" => Some(0x1d),
            "BRACKETRIGHT" | "]" => Some(0x1e),
            "KEYO" | "O" => Some(0x1f),
            "KEYU" | "U" => Some(0x20),
            "BRACKETLEFT" | "[" => Some(0x21),
            "KEYI" | "I" => Some(0x22),
            "KEYP" | "P" => Some(0x23),
            "ENTER" | "RETURN" => Some(0x24),
            "KEYL" | "L" => Some(0x25),
            "KEYJ" | "J" => Some(0x26),
            "QUOTE" | "'" => Some(0x27),
            "KEYK" | "K" => Some(0x28),
            "SEMICOLON" | ";" => Some(0x29),
            "BACKSLASH" | "\\" => Some(0x2a),
            "COMMA" | "," => Some(0x2b),
            "SLASH" | "/" => Some(0x2c),
            "KEYN" | "N" => Some(0x2d),
            "KEYM" | "M" => Some(0x2e),
            "PERIOD" | "." => Some(0x2f),
            "TAB" => Some(0x30),
            "SPACE" => Some(0x31),
            "BACKQUOTE" | "`" => Some(0x32),
            "BACKSPACE" => Some(0x33),
            "ESCAPE" | "ESC" => Some(0x35),
            "F17" => Some(0x40),
            "NUMPADDECIMAL" => Some(0x41),
            "NUMPADMULTIPLY" => Some(0x43),
            "NUMPADADD" => Some(0x45),
            "PRINTSCREEN" => Some(0x46),
            "NUMLOCK" => Some(0x47),
            "NUMPADDIVIDE" => Some(0x4b),
            "NUMPADENTER" => Some(0x4c),
            "NUMPADSUBTRACT" => Some(0x4e),
            "F18" => Some(0x4f),
            "F19" => Some(0x50),
            "NUMPADEQUAL" => Some(0x51),
            "NUMPAD0" | "NUM0" => Some(0x52),
            "NUMPAD1" | "NUM1" => Some(0x53),
            "NUMPAD2" | "NUM2" => Some(0x54),
            "NUMPAD3" | "NUM3" => Some(0x55),
            "NUMPAD4" | "NUM4" => Some(0x56),
            "NUMPAD5" | "NUM5" => Some(0x57),
            "NUMPAD6" | "NUM6" => Some(0x58),
            "NUMPAD7" | "NUM7" => Some(0x59),
            "F20" => Some(0x5a),
            "NUMPAD8" | "NUM8" => Some(0x5b),
            "NUMPAD9" | "NUM9" => Some(0x5c),
            "F5" => Some(0x60),
            "F6" => Some(0x61),
            "F7" => Some(0x62),
            "F3" => Some(0x63),
            "F8" => Some(0x64),
            "F9" => Some(0x65),
            "F11" => Some(0x67),
            "F13" => Some(0x69),
            "F16" => Some(0x6a),
            "F14" => Some(0x6b),
            "F10" => Some(0x6d),
            "F12" => Some(0x6f),
            "F15" => Some(0x71),
            "INSERT" => Some(0x72),
            "HOME" => Some(0x73),
            "PAGEUP" => Some(0x74),
            "DELETE" => Some(0x75),
            "F4" => Some(0x76),
            "END" => Some(0x77),
            "F2" => Some(0x78),
            "PAGEDOWN" => Some(0x79),
            "F1" => Some(0x7a),
            "ARROWLEFT" | "LEFT" => Some(0x7b),
            "ARROWRIGHT" | "RIGHT" => Some(0x7c),
            "ARROWDOWN" | "DOWN" => Some(0x7d),
            "ARROWUP" | "UP" => Some(0x7e),
            _ => None,
        }
    }
}
