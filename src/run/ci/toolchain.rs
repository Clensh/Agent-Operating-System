//! Select a signed toolchain for one process tree. Pin its versioned
//! directory once, without changing global links or running project code.
use crate::jobs::Task;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::Command,
};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Toolchain {
    Node24,
}

pub(super) struct Selected {
    pub name: Toolchain,
    path: OsString,
}

impl Toolchain {
    pub fn parse(name: &str) -> Result<Self> {
        Self::deserialize(serde_json::Value::String(name.into()))
            .context("unknown toolchain. Try node24")
    }

    // Only attach a starter pin to runners that actually use this tool.
    // Custom steps may still need a scoped runtime for their children.
    pub fn applies_to(self, task: Task) -> bool {
        match self {
            Self::Node24 => matches!(task, Task::TestNpm | Task::TestNode),
        }
    }

    pub fn select(self) -> Result<Selected> {
        let path = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        self.at(Path::new("/opt/agent-os"), &path)
    }

    fn at(self, base: &Path, path: &OsStr) -> Result<Selected> {
        match self {
            Self::Node24 => {
                let pins: serde_json::Value =
                    serde_json::from_str(include_str!("../../../os/runtime/tools.json"))?;
                let version = pins["node24"]["version"]
                    .as_str()
                    .context("missing Node 24 pin")?;
                let dir = base.join("tools").join(format!("node24-{version}"));
                let bin = dir.join("bin");
                let alias = base.join("sdk/bin/node24");
                ensure!(
                    alias.canonicalize().is_ok_and(|v| v == bin.join("node")),
                    "node24 is unavailable or does not match this release. Check the installed Agent OS tools"
                );
                for exe in ["node", "npm", "npx"] {
                    let file = bin
                        .join(exe)
                        .canonicalize()
                        .context("incomplete node24 toolchain")?;
                    let info = fs::metadata(&file)?;
                    ensure!(
                        file.starts_with(&dir)
                            && info.is_file()
                            && info.permissions().mode() & 0o111 != 0,
                        "invalid node24 executable {exe}"
                    );
                }
                let path = env::join_paths(std::iter::once(bin).chain(env::split_paths(path)))?;
                Ok(Selected { name: self, path })
            }
        }
    }
}

impl Selected {
    pub fn apply(&self, cmd: &mut tokio::process::Command) {
        cmd.env("PATH", &self.path);
    }
}

pub fn launch(args: &[String]) -> Result<()> {
    let [name, sep, exe, argv @ ..] = args else {
        bail!("usage: aos with node24 -- COMMAND [ARG ...]");
    };
    ensure!(
        sep == "--" && !exe.is_empty(),
        "usage: aos with node24 -- COMMAND [ARG ...]"
    );
    let chain = Toolchain::parse(name)?.select()?;
    // Replace this process. Signals, inherited stdio and the exact exit
    // status reach the caller without a shell or forwarding process.
    Err(Command::new(exe).args(argv).env("PATH", chain.path).exec())
        .context("cannot start toolchain command")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn one_path_selects_node_npm_and_child_commands_and_rejects_foreign_links() {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().canonicalize().unwrap();
        let p: serde_json::Value =
            serde_json::from_str(include_str!("../../../os/runtime/tools.json")).unwrap();
        let version = p["node24"]["version"].as_str().unwrap();
        assert!(version.starts_with("24."));
        let bin = base.join("tools").join(format!("node24-{version}/bin"));
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(base.join("sdk/bin")).unwrap();
        symlink(bin.join("node"), base.join("sdk/bin/node24")).unwrap();
        for exe in ["node", "npm", "npx"] {
            let at = bin.join(exe);
            fs::write(&at, format!("#!/bin/sh\necho {exe}\n")).unwrap();
            fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let pick = || Toolchain::Node24.at(&base, OsStr::new("/usr/bin:/bin"));
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-ec", "node; npm; npx"]);
        pick().unwrap().apply(&mut cmd);
        let output = cmd.as_std_mut().output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"node\nnpm\nnpx\n");
        fs::remove_file(bin.join("npm")).unwrap();
        symlink("/bin/sh", bin.join("npm")).unwrap();
        assert!(pick().is_err());
    }
}
