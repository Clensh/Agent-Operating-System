//! A device authorization for the workstation account. Only the short-lived
//! user code crosses SSH. The GitHub CLI owns both the token and Git helper.
mod checkout;
use super::{FileLock, Paths};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, ffi::OsString, fs, io::IsTerminal, os::unix::fs::DirBuilderExt, path::Path,
    process::Stdio, time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
    time::timeout,
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Login,
    Status,
    Clone {
        repository: String,
        name: Option<String>,
    },
}

const URL: &str = "https://github.com/login/device";
const SHORT: Duration = Duration::from_secs(18);
const APPROVAL: Duration = Duration::from_secs(900);

fn device_code(line: &str) -> Option<&str> {
    let code = line.split_once("copy your one-time code:")?.1.trim();
    (code.len() == 9
        && code.bytes().enumerate().all(|(i, b)| {
            if i == 4 {
                b == b'-'
            } else {
                b.is_ascii_uppercase() || b.is_ascii_digit()
            }
        }))
    .then_some(code)
}

struct Client<'a> {
    home: &'a Path,
    path: OsString,
}

impl Client<'_> {
    fn command(&self, name: &str) -> Command {
        let mut child = Command::new(name);
        child
            .current_dir(self.home)
            .env_clear()
            .env("HOME", self.home)
            .env("PATH", &self.path)
            .env("LANG", "C.UTF-8")
            .env("GH_BROWSER", "/bin/true")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Without an explicit address a headless keyring lookup can autostart
        // a D-Bus daemon that survives the login and keeps maintenance busy.
        #[cfg(target_os = "linux")]
        {
            let bus = env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .filter(|s| s.starts_with("unix:") && !s.contains(';'))
                .unwrap_or_else(|| "unix:path=/run/agent-os-user/bus".into());
            child.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        child
    }

    async fn authorize(&self, announce: impl FnOnce(&str)) -> Result<()> {
        let mut child = self
            .command("gh")
            .args([
                "auth",
                "login",
                "--web",
                "--expiring",
                "--hostname",
                "github.com",
                "--git-protocol",
                "https",
            ])
            .stderr(Stdio::piped())
            .spawn()?;
        // Never forward raw stderr, arbitrary URLs, or credential output.
        let mut lines = BufReader::new(
            child
                .stderr
                .take()
                .context("missing login prompt")?
                .take(16384),
        )
        .lines();
        let code = timeout(SHORT, async {
            while let Some(line) = lines.next_line().await? {
                if let Some(code) = device_code(&line) {
                    return Ok(code.to_owned());
                }
            }
            bail!("GitHub did not issue a device code")
        })
        .await??;
        announce(&code);
        let result = timeout(APPROVAL, async {
            while lines.next_line().await?.is_some() {}
            child.wait().await
        })
        .await??;
        ensure!(result.success(), "GitHub approval failed or expired");
        Ok(())
    }

    async fn connect(&self, action: Action, announce: impl FnOnce(&str)) -> Result<Value> {
        if let Action::Clone { repository, name } = action {
            return self.checkout(&repository, name.as_deref()).await;
        }
        let login = matches!(action, Action::Login);
        let signed_in = timeout(
            SHORT,
            self.command("gh")
                .args(["auth", "status", "--hostname", "github.com", "--active"])
                .status(),
        )
        .await??;
        if !signed_in.success() {
            if !login {
                return Ok(json!({"state":"signed_out"}));
            }
            let dir = self.home.join(".config/gh");
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)?;
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "unexpected GitHub configuration path"
            );
            self.authorize(announce).await?;
        }
        let response = timeout(
            SHORT,
            self.command("gh")
                .args(["api", "--hostname", "github.com", "user", "--jq", ".login"])
                .stdout(Stdio::piped())
                .output(),
        )
        .await??;
        let account = std::str::from_utf8(&response.stdout)?.trim();
        ensure!(
            response.status.success()
                && (1..=64).contains(&account.len())
                && account
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "could not verify the GitHub account"
        );
        if login {
            let setup = timeout(
                SHORT,
                self.command("gh")
                    .args(["auth", "setup-git", "--hostname", "github.com"])
                    .status(),
            )
            .await??;
            ensure!(setup.success(), "could not register the GitHub Git helper");
        }
        let git = timeout(
            SHORT,
            self.command("git")
                .args([
                    "config",
                    "--global",
                    "--get-all",
                    "credential.https://github.com.helper",
                ])
                .stdout(Stdio::piped())
                .output(),
        )
        .await??;
        let helper = String::from_utf8_lossy(&git.stdout);
        let configured = git.status.success()
            && helper.lines().any(|line| {
                line.starts_with('!')
                    && (line == "!gh auth git-credential"
                        || line.ends_with("/gh auth git-credential"))
            });
        ensure!(
            !login || configured,
            "could not confirm the GitHub Git helper"
        );
        Ok(json!({"state":"ready","account":account,"https":configured}))
    }
}

pub(crate) async fn run(
    paths: &Paths,
    action: Action,
    announce: impl FnOnce(&str),
) -> Result<Value> {
    ensure!(!paths.draining(), "maintenance pending");
    let path = if Path::new("/opt/agent-os/sdk/bin/gh").is_file() {
        OsString::from("/opt/agent-os/sdk/bin:/usr/bin:/bin")
    } else {
        env::var_os("PATH").context("PATH missing")?
    };
    let _lock = FileLock::acquire(fs::File::open(&paths.home)?)
        .context("a GitHub connection check is already running")?;
    Client {
        home: &paths.home,
        path,
    }
    .connect(action, announce)
    .await
}

pub fn terminal(args: &[String]) -> Result<()> {
    let action = match args {
        [cmd] if cmd == "login" => Action::Login,
        [cmd] if cmd == "status" => Action::Status,
        [cmd, repository, rest @ ..] if cmd == "clone" && rest.len() <= 1 => Action::Clone {
            repository: repository.clone(),
            name: rest.first().cloned(),
        },
        _ => bail!("expected aos github login, status or clone OWNER/REPO [NAME]"),
    };
    if matches!(action, Action::Login) {
        ensure!(
            std::io::stderr().is_terminal(),
            "run login in a private interactive terminal"
        );
    }
    let paths = Paths::from_env();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run(&paths, action, |code| {
            eprintln!("Open {URL} and enter {code} to authorize this workstation.")
        }))?;
    println!("{result}");
    ensure!(
        !matches!(result["state"].as_str(), Some("exists" | "clone_failed")),
        "could not import project"
    );
    Ok(())
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
