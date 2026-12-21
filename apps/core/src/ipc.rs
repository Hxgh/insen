//! One small JSON request and reply per local connection. Only the user's
//! private application directory is used; audio never crosses this boundary.
use crate::{Core, CoreCommand, CoreStatus, config};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const SOCKET: &str = "core.sock";
const TIMEOUT: Duration = Duration::from_secs(2);
const STREAM_HEARTBEAT: Duration = Duration::from_millis(1200);
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_STREAM_LINE: usize = 16 * 1024;

pub struct Endpoint {
    listener: UnixListener,
    path: PathBuf,
    _lock: File,
}

impl Endpoint {
    pub fn bind(dir: &Path) -> Result<Self> {
        config::prepare(dir)?;
        let lock = File::create(dir.join("core.lock"))?;
        lock.try_lock().context("应声已启动")?;
        let path = dir.join(SOCKET);
        if path.try_exists()? {
            fs::remove_file(&path)?;
        }
        Ok(Self {
            listener: UnixListener::bind(&path)?,
            path,
            _lock: lock,
        })
    }

    pub fn serve(self, core: Core) {
        for stream in self.listener.incoming().flatten() {
            let Ok(command) = receive::<CoreCommand>(&stream) else {
                continue;
            };
            #[cfg(target_os = "macos")]
            if matches!(command, CoreCommand::Subscribe) {
                let core = core.clone();
                let _ = std::thread::Builder::new()
                    .name("status-stream".into())
                    .spawn(move || serve_subscription(stream, core));
                continue;
            }
            let _ = respond_command(stream, command, &core);
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn receive<T: DeserializeOwned>(stream: &UnixStream) -> Result<T> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    let mut bytes = Vec::new();
    stream.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "消息过长");
    Ok(serde_json::from_slice(&bytes)?)
}

fn send(mut stream: &UnixStream, msg: &impl Serialize) -> Result<()> {
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(&serde_json::to_vec(msg)?)?;
    stream.shutdown(Shutdown::Write)?;
    Ok(())
}

#[cfg(test)]
fn respond(stream: UnixStream, core: &Core) -> Result<()> {
    let command = receive(&stream)?;
    respond_command(stream, command, core)
}

fn respond_command(stream: UnixStream, command: CoreCommand, core: &Core) -> Result<()> {
    #[cfg(target_os = "macos")]
    let input = matches!(command, CoreCommand::UseAsInput);
    let result = core.execute(command).map_err(|_| {
        #[cfg(target_os = "macos")]
        if input {
            return "无法设为系统输入";
        }
        "设置未保存"
    });
    send(&stream, &result)
}

#[cfg(target_os = "macos")]
fn write_line(stream: &mut UnixStream, bytes: &[u8]) -> Result<()> {
    stream.write_all(bytes)?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn serve_subscription(mut stream: UnixStream, core: Core) {
    let Some(_guard) = core.begin_subscription() else {
        return;
    };
    if stream.set_write_timeout(Some(TIMEOUT)).is_err() {
        return;
    }
    let _ = core.probe_environment(false);
    let mut last_probe = Instant::now();
    let (mut seen, initial) = core.snapshot();
    let Ok(payload) = serde_json::to_vec(&initial) else {
        return;
    };
    if write_line(&mut stream, &payload).is_err() {
        return;
    }
    while let Some((next_ver, mut status)) = core.wait_change(seen, STREAM_HEARTBEAT) {
        let mut version = next_ver;
        if last_probe.elapsed() >= Duration::from_secs(1) {
            last_probe = Instant::now();
            let _ = core.probe_environment(false);
            let (probed_ver, probed_status) = core.snapshot();
            version = probed_ver;
            status = probed_status;
        }
        if version != seen {
            seen = version;
            let Ok(payload) = serde_json::to_vec(&status) else {
                return;
            };
            if write_line(&mut stream, &payload).is_err() {
                return;
            }
        } else if write_line(&mut stream, b"").is_err() {
            return;
        }
    }
}

/// Long-lived NDJSON status push stream for the active settings window.
/// Falls back cleanly with an error when talking to older cores.
#[cfg(target_os = "macos")]
pub fn subscribe(dir: &Path, mut on_status: impl FnMut(CoreStatus)) -> Result<(), String> {
    let stream = match UnixStream::connect(dir.join(SOCKET)) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Err("应声未运行".into());
        }
        Err(_) => return Err("无法连接应声".into()),
    };
    send(&stream, &CoreCommand::Subscribe).map_err(|_| "应声暂未响应".to_owned())?;
    stream
        .set_read_timeout(Some(STREAM_READ_TIMEOUT))
        .map_err(|_| "无法连接应声".to_owned())?;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::with_capacity(512);
    let mut received_any = false;
    loop {
        line.clear();
        let n = (&mut reader)
            .take((MAX_STREAM_LINE + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| "应声暂未响应".to_owned())?;
        if n == 0 {
            return Err(if received_any {
                "应声连接已断开".into()
            } else {
                "应声暂未支持状态推送".into()
            });
        }
        if line.len() > MAX_STREAM_LINE {
            return Err("应声版本不匹配".into());
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let status: CoreStatus = serde_json::from_slice(trimmed).map_err(|_| {
            if received_any {
                "应声暂未响应".to_owned()
            } else {
                "应声版本不匹配".to_owned()
            }
        })?;
        received_any = true;
        on_status(status);
    }
}

// Only a missing or stale socket means there is no listener. A slow or
// incompatible listener must never be treated as permission to launch another.
fn try_request(dir: &Path, command: CoreCommand) -> Result<Option<CoreStatus>, String> {
    let stream = match UnixStream::connect(dir.join(SOCKET)) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Ok(None);
        }
        Err(_) => return Err("无法连接应声".into()),
    };
    let exchange = || -> Result<Result<CoreStatus, String>> {
        send(&stream, &command)?;
        receive(&stream)
    };
    exchange()
        .map_err(|error| {
            if error
                .downcast_ref::<serde_json::Error>()
                .is_some_and(serde_json::Error::is_data)
            {
                "应声版本不匹配".to_owned()
            } else {
                "应声暂未响应".to_owned()
            }
        })?
        .map(Some)
}

pub fn request(dir: &Path, command: CoreCommand) -> Result<CoreStatus, String> {
    try_request(dir, command)?.ok_or_else(|| "应声未运行".into())
}

/// Used only at login recovery or on explicit retry, never by status polling.
pub fn ensure_running(
    dir: &Path,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if try_request(dir, CoreCommand::Status)?.is_some() {
        return Ok(());
    }
    launch()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if try_request(dir, CoreCommand::Status)?.is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Err("应声启动超时".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn startup_recovers_missing_and_stale_sockets_but_never_restarts_a_listener() {
        for stale in [false, true] {
            let temp = tempfile::tempdir_in("/tmp").unwrap();
            let dir = temp.path();
            if stale {
                drop(UnixListener::bind(dir.join(SOCKET)).unwrap());
            }
            let mut worker = None;
            ensure_running(dir, || {
                let path = dir.to_owned();
                worker = Some(std::thread::spawn(move || {
                    let endpoint = Endpoint::bind(&path).unwrap();
                    let (core, _events) = Core::new(path, |_| {}, || {}).unwrap();
                    for _ in 0..2 {
                        let stream = endpoint.listener.accept().unwrap().0;
                        assert!(matches!(receive(&stream).unwrap(), CoreCommand::Status));
                        send(&stream, &Ok::<_, String>(core.status())).unwrap();
                    }
                }));
                Ok(())
            })
            .unwrap();
            ensure_running(dir, || panic!("already running")).unwrap();
            worker.unwrap().join().unwrap();
            assert_eq!(request(dir, CoreCommand::Status).unwrap_err(), "应声未运行");
            assert_eq!(
                ensure_running(dir, || Err("launch failed".into())).unwrap_err(),
                "launch failed"
            );
        }
    }

    #[test]
    fn broken_response_is_not_a_missing_core() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path();
        let listener = UnixListener::bind(dir.join(SOCKET)).unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _: CoreCommand = receive(&stream).unwrap();
        });
        assert_eq!(
            ensure_running(dir, || panic!("listener accepted the request")).unwrap_err(),
            "应声暂未响应"
        );
        worker.join().unwrap();
    }

    #[test]
    fn pre_upgrade_core_is_not_reported_as_stopped() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path();
        let listener = UnixListener::bind(dir.join(SOCKET)).unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _: CoreCommand = receive(&stream).unwrap();
            send(
                &stream,
                &serde_json::json!({"Ok": {
                    "connection":"denied", "deviceName":null, "model":null, "battery":null,
                    "saved":true, "streaming":false, "micAvailable":false, "level":0,
                    "gain":100, "voiceKey":false, "mapped":false
                }}),
            )
            .unwrap();
        });
        assert_eq!(
            ensure_running(dir, || panic!("incompatible listener")).unwrap_err(),
            "应声版本不匹配"
        );
        worker.join().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn subscription_streams_changes_and_clears_settings_active_on_drop() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path().to_owned();
        let endpoint = Endpoint::bind(&dir).unwrap();
        let (core, _rx) = Core::new(dir.clone(), |_| {}, || {}).unwrap();
        let server_core = core.clone();
        let server = std::thread::spawn(move || {
            let stream = endpoint.listener.accept().unwrap().0;
            let cmd: CoreCommand = receive(&stream).unwrap();
            assert!(matches!(cmd, CoreCommand::Subscribe));
            serve_subscription(stream, server_core);
        });
        let dir_for_client = dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let client = std::thread::spawn(move || {
            let _ = subscribe(&dir_for_client, |status| {
                let _ = tx.send(status);
            });
        });
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(first.gain, 100);
        assert!(core.settings_active());
        core.update(|s| s.battery = Some(87));
        let second = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(second.battery, Some(87));
        core.shutdown();
        server.join().unwrap();
        client.join().unwrap();
        assert!(!core.settings_active());
    }

    #[test]
    fn private_endpoint_roundtrip_and_recovery() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path();
        let endpoint = Endpoint::bind(dir).unwrap();
        assert!(Endpoint::bind(dir).is_err());
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        let (core, _) = Core::new(dir.to_owned(), |_| {}, || {}).unwrap();
        let worker = std::thread::spawn(move || {
            for _ in 0..2 {
                respond(endpoint.listener.accept().unwrap().0, &core).unwrap();
            }
        });
        assert_eq!(
            request(dir, CoreCommand::SetGain { percent: 155 })
                .unwrap()
                .gain,
            155
        );
        assert_eq!(request(dir, CoreCommand::Status).unwrap().gain, 155);
        worker.join().unwrap();
        assert!(!dir.join(SOCKET).exists());
        assert!(request(dir, CoreCommand::Status).is_err());
        assert!(Endpoint::bind(dir).is_ok());
    }
}
