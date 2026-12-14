//! Only explicit verification tasks become processes. Keep user-supplied
//! project names out of argument lists and cap compiler parallelism.
use super::Task;
use anyhow::{Result, bail, ensure};
use std::path::Path;
use tokio::process::Command;

pub(super) fn plan(task: Task, root: &Path, slots: usize) -> Result<Vec<Command>> {
    let git = |args: &[&str]| {
        let mut cmd = Command::from(crate::project::inspection(root));
        cmd.args(args);
        cmd
    };
    let slots = slots.min(crate::system::build_cap()).to_string();
    Ok(match task {
        Task::CheckDiff => vec![
            git(&["diff", "--check", "--no-ext-diff", "--no-textconv", "--"]),
            git(&[
                "diff",
                "--check",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--",
            ]),
        ],
        Task::VerifyGit => vec![git(&[
            "fsck",
            "--no-dangling",
            "--connectivity-only",
            "--no-progress",
        ])],
        Task::TestRust => {
            ensure!(
                root.join("Cargo.toml").is_file() && root.join("Cargo.lock").is_file(),
                "Rust tests require Cargo.toml and Cargo.lock"
            );
            let mut cmd = Command::new("cargo");
            cmd.args(["test", "--locked", "--quiet", "--jobs", &slots])
                .env("RUST_TEST_THREADS", &slots)
                .env("CARGO_TERM_COLOR", "never");
            vec![cmd]
        }
        Task::TestPython => {
            let local = root.join(".venv/bin/python");
            let mut cmd = if local.is_file() {
                Command::new(local)
            } else {
                Command::new("python3")
            };
            cmd.args(["-B", "-m", "unittest", "discover"]);
            if root.join("tests").is_dir() {
                cmd.args(["-s", "tests"]);
            }
            vec![cmd]
        }
        Task::TestNpm => {
            ensure!(
                root.join("package.json").is_file(),
                "npm tests require package.json"
            );
            let mut cmd = Command::new("npm");
            cmd.args(["--offline", "test"])
                .env("CI", "true")
                .env("npm_config_update_notifier", "false")
                .env("npm_config_jobs", &slots);
            vec![cmd]
        }
        Task::Unsupported => bail!("This check requires a different Agent OS release."),
        Task::Map => {
            let mut cmd = Command::new(std::env::current_exe()?.with_file_name("aos"));
            cmd.arg("map");
            vec![cmd]
        }
    })
}
