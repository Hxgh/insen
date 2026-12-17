//! One small JSON request and reply per local connection. Only the user's
//! private application directory is used; audio never crosses this boundary.
use crate::{Core, CoreCommand, CoreStatus, config};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

const SOCKET: &str = "core.sock";
const TIMEOUT: Duration = Duration::from_secs(2);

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
            let _ = respond(stream, &core);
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

fn respond(stream: UnixStream, core: &Core) -> Result<()> {
    let command = receive(&stream)?;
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

pub fn request(dir: &Path, command: CoreCommand) -> Result<CoreStatus, String> {
    let exchange = || -> Result<Result<CoreStatus, String>> {
        let stream = UnixStream::connect(dir.join(SOCKET))?;
        send(&stream, &command)?;
        receive(&stream)
    };
    exchange().map_err(|error| {
        if error
            .downcast_ref::<serde_json::Error>()
            .is_some_and(serde_json::Error::is_data)
        {
            "应声版本不匹配".to_owned()
        } else {
            "应声未运行".to_owned()
        }
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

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
            request(dir, CoreCommand::Status).unwrap_err(),
            "应声版本不匹配"
        );
        worker.join().unwrap();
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
