mod shell;

use anyhow::Result;
use insen_core::{Core, config::default_dir, ipc::Endpoint, worker};

fn main() -> Result<()> {
    let dir = default_dir();
    let endpoint = Endpoint::bind(&dir)?;
    let (core, receiver) = Core::new(dir, shell::select_device, shell::refresh)?;
    core.set_settings_active_hook(shell::sync_settings);
    let ipc = core.clone();
    std::thread::Builder::new()
        .name("settings".into())
        .spawn(move || endpoint.serve(ipc))?;
    let bridge = core.clone();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || worker::run(bridge, receiver))?;
    let events = core.events();
    shell::run(core.clone(), events);
    core.shutdown();
    Ok(())
}
