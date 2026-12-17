use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    ExitUi,
    DestroyWindow,
    Quit,
}

pub fn close(explicit_quit: bool, separate_core: bool, tray_running: bool) -> Close {
    if explicit_quit || !tray_running {
        return Close::Quit;
    }
    if separate_core {
        Close::ExitUi
    } else {
        Close::DestroyWindow
    }
}

pub fn show_on_launch(login: bool, background_available: bool, explicit_open: bool) -> bool {
    explicit_open || !login || !background_available
}

pub fn set_login<E>(
    saved: &mut bool,
    requested: bool,
    register_and_read: impl FnOnce(bool) -> Result<bool, E>,
) -> Result<bool, E> {
    let actual = register_and_read(requested)?;
    *saved = actual;
    Ok(actual)
}

pub fn is_valid_installed_exe(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        if raw.contains("/Volumes/") || raw.contains("/AppTranslocation/") {
            return false;
        }
        let in_app_bundle = path
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS"))
            .and_then(|p| p.parent())
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents"))
            .and_then(|p| p.parent())
            .is_some_and(|app| app.extension().and_then(|e| e.to_str()) == Some("app"));
        if !in_app_bundle {
            return false;
        }
    }
    !raw.contains("/target/") && !raw.contains("\\target\\")
}

#[allow(dead_code)]
pub fn xml_escape(raw: &str) -> String {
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

#[allow(dead_code)]
pub fn launch_agent_plist(label: &str, program: &str, args: &[&str]) -> String {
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

fn read_bounded_line(
    stream: &mut TcpStream,
    max_bytes: usize,
    total_wait: Duration,
) -> Option<String> {
    let deadline = Instant::now() + total_wait;
    let mut buf = Vec::with_capacity(64);
    let mut chunk = [0u8; 64];
    loop {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if rem.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(rem));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(max_bytes.saturating_sub(buf.len()));
                buf.extend_from_slice(&chunk[..take]);
                if buf.contains(&b'\n') || buf.len() >= max_bytes {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

fn read_ack(stream: &mut TcpStream) -> bool {
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut ack = [0u8; 16];
    let mut filled = 0usize;
    while filled < ack.len() {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if rem.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(rem));
        match stream.read(&mut ack[filled..]) {
            Ok(0) => break,
            Ok(n) => {
                filled += n;
                if ack[..filled].starts_with(b"OK") {
                    return true;
                }
                if filled >= 2 && !ack[..filled].starts_with(b"OK") {
                    return false;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    ack[..filled].starts_with(b"OK")
}

pub fn acquire_single_instance(port_file: &Path, magic: &str) -> Option<TcpListener> {
    let existing_port = std::fs::read_to_string(port_file)
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .filter(|&port| port > 0);
    if let Some(port) = existing_port {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
            let mut payload = String::with_capacity(magic.len() + 1);
            payload.push_str(magic);
            payload.push('\n');
            if stream.write_all(payload.as_bytes()).is_ok()
                && stream.flush().is_ok()
                && read_ack(&mut stream)
            {
                return None;
            }
        }
    }

    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(l) => l,
        Err(_) => return None,
    };
    if let Ok(addr) = listener.local_addr() {
        if let Some(parent) = port_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = port_file.with_extension("port.tmp");
        let port_str = addr.port().to_string();
        if std::fs::write(&tmp, &port_str).is_ok() {
            let _ = std::fs::rename(&tmp, port_file);
        } else {
            let _ = std::fs::write(port_file, &port_str);
        }
    }
    Some(listener)
}

#[allow(dead_code)]
pub fn spawn_focus_loop(
    listener: TcpListener,
    magic: &'static str,
    on_focus: impl Fn() + Send + 'static,
) {
    let guard = SingleInstance::from_listener(listener, magic);
    guard.attach_focus(on_focus);
}

type FocusCallback = Arc<Mutex<Box<dyn Fn() + Send>>>;

#[derive(Clone)]
#[allow(dead_code)]
pub struct SingleInstance {
    pending_focus: Arc<AtomicBool>,
    on_focus: Arc<Mutex<Option<FocusCallback>>>,
}

#[allow(dead_code)]
impl SingleInstance {
    pub fn acquire(port_file: &Path, magic: &'static str) -> Option<Self> {
        let listener = acquire_single_instance(port_file, magic)?;
        Some(Self::from_listener(listener, magic))
    }

    pub fn from_listener(listener: TcpListener, magic: &'static str) -> Self {
        let pending_focus = Arc::new(AtomicBool::new(false));
        let on_focus: Arc<Mutex<Option<FocusCallback>>> = Arc::new(Mutex::new(None));
        let pending_bg = Arc::clone(&pending_focus);
        let cb_bg = Arc::clone(&on_focus);
        let _ = std::thread::Builder::new()
            .name("kit-single-instance".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(mut stream) = incoming else {
                        break;
                    };
                    let Some(line) =
                        read_bounded_line(&mut stream, 256, Duration::from_millis(400))
                    else {
                        continue;
                    };
                    if line.trim() == magic {
                        let _ = stream.write_all(b"OK\n");
                        let _ = stream.flush();
                        let cb = {
                            let guard = cb_bg.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.is_none() {
                                pending_bg.store(true, Ordering::SeqCst);
                            }
                            guard.clone()
                        };
                        if let Some(cb) = cb {
                            let f = cb.lock().unwrap_or_else(|e| e.into_inner());
                            f();
                        }
                    }
                }
            });
        Self {
            pending_focus,
            on_focus,
        }
    }

    pub fn attach_focus(&self, cb: impl Fn() + Send + 'static) {
        let cb: FocusCallback = Arc::new(Mutex::new(Box::new(cb)));
        let should_fire = {
            let mut guard = self.on_focus.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(Arc::clone(&cb));
            self.pending_focus.swap(false, Ordering::SeqCst)
        };
        if should_fire {
            let f = cb.lock().unwrap_or_else(|e| e.into_inner());
            f();
        }
    }
}
