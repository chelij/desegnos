use std::{io, os::unix::process::CommandExt, process::Command};

#[path = "../../crates/desegnos-ui/src/backend_environment.rs"]
mod backend_environment;

pub fn prepare() -> io::Result<()> {
    if let Some((key, value)) = backend_environment::explicit_sync_override() {
        return Err(Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env(key, value)
            .exec());
    }
    Ok(())
}
