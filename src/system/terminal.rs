//! Local terminal operations. Never route arbitrary programs through HTTP or MCP.
use super::Paths;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    env, fs, io,
    os::unix::process::CommandExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

impl Paths {
    pub fn request_desktop(&self, start: bool) -> io::Result<()> {
        let marker = self.run.join("desktop.requested");
        let _admission = self.admission()?;
        if start {
            if !self.mode().agents {
                return Err(io::Error::other("desktop disabled in this mode"));
            }
            if self.draining() {
                return Err(io::Error::other("maintenance pending"));
            }
            let _ = fs::remove_file(self.run.join("desktop.failed"));
            match fs::File::create_new(marker) {
                Ok(_) => Ok(()),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(err) => Err(err),
            }
        } else {
            match fs::remove_file(marker) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            }
        }
    }
}

fn helper(mut command: Command, name: &str, args: &[String]) -> Result<()> {
    // Bind scripts to the same immutable release as this binary, including
    // during an atomic switch of the current slot.
    let binary = env::current_exe()?;
    let release = binary
        .parent()
        .and_then(|p| p.parent())
        .context("no release directory")?;
    let file = release.join("os/runtime").join(name);
    ensure!(file.is_file(), "requires the installed Agent OS runtime");
    Err(command.arg(file).args(args).exec().into())
}

pub fn host(action: &str, args: &[String]) -> Result<()> {
    let paths = Paths::from_env();
    if action == "inspect" {
        let mut py = Command::new("/usr/bin/python3");
        py.args(["-I", "-B"]);
        if matches!(args, [flag] if flag == "--help" || flag == "-h") {
            return helper(py, "language.py", args);
        }
        ensure!(!paths.draining(), "maintenance pending");
        let mut request = Vec::new();
        let args = match args {
            [flag, rest @ ..] if flag == "--wait-index" => {
                request.push(flag.clone());
                rest
            }
            _ => args,
        };
        ensure!(
            matches!(args.len(), 3 | 4),
            "expected aos inspect [--wait-index] PATH LINE COLUMN [SHA256]"
        );
        let index = crate::project::Index::load(&env::current_dir()?)?;
        let hash = index.context(&args[0])?.sha256;
        ensure!(args.get(3).is_none_or(|h| h == &hash), "file changed");
        request.push("--".into());
        request.extend_from_slice(&args[..3]);
        request.push(hash);
        return helper(py, "language.py", &request);
    }
    if action == "browser" {
        ensure!(!args.is_empty() || !paths.draining(), "maintenance pending");
        return helper(
            Command::new("/opt/agent-os/sdk/bin/node"),
            "browser.mjs",
            args,
        );
    }
    let requested = match args.first().map(String::as_str) {
        Some("status") if args.len() == 1 => None,
        Some("start") if args.len() == 1 => Some(true),
        Some("stop") if args.len() == 2 && args[1] == "--confirm" => Some(false),
        Some("start" | "stop" | "status") => bail!("expected status, start or stop --confirm"),
        _ => {
            let mut py = Command::new("/usr/bin/python3");
            py.args(["-I", "-B"]).env("AOS_RUNTIME", &paths.run);
            return helper(py, "screen.py", args);
        }
    };
    if let Some(start) = requested {
        paths
            .request_desktop(start)
            .context("could not request desktop transition")?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while paths.desktop_state() != if start { "running" } else { "off" } {
            ensure!(paths.desktop_state() != "failed", "desktop startup failed");
            ensure!(
                Instant::now() < deadline,
                "desktop transition timed out, check aos desktop status"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }
    println!(
        "{}",
        json!({"state":paths.desktop_state(),"drain":paths.draining()})
    );
    Ok(())
}
