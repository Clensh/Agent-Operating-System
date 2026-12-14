use agent_os::{console, system::Paths};
use anyhow::{Context, Result};
use std::{env, fs, path::PathBuf};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let paths = Paths::from_env();
    let credentials = env::var_os("CREDENTIALS_DIRECTORY")
        .map(PathBuf::from)
        .context("missing service credentials")?;
    let key = fs::read(credentials.join("access"))?;
    let web = env::var_os("AOS_WEB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/opt/agent-os/current/web"));
    let app = console::router(paths.clone(), key, web)?;
    let socket = match listenfd::ListenFd::from_env().take_unix_listener(0)? {
        Some(socket) => socket,
        None => {
            let file = paths.run.join("console.sock");
            let socket = std::os::unix::net::UnixListener::bind(&file)?;
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
            socket
        }
    };
    socket.set_nonblocking(true)?;
    axum::serve(tokio::net::UnixListener::from_std(socket)?, app).await?;
    Ok(())
}
