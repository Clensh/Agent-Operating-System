//! Only explicit verification tasks become processes. Keep user-supplied
//! project names out of argument lists and cap compiler parallelism.
use super::Task;
use anyhow::{Result, ensure};
use std::path::Path;
use tokio::process::Command;

pub(super) fn plan(task: Task, root: &Path, slots: usize) -> Result<Vec<Command>> {
    let git = |args: &[&str]| {
        let mut cmd = Command::from(crate::project::inspection(root));
        cmd.args(args);
        cmd
    };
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
            let slots = slots.min(crate::system::build_cap());
            ensure!(
                root.join("Cargo.toml").is_file() && root.join("Cargo.lock").is_file(),
                "Rust tests require Cargo.toml and Cargo.lock"
            );
            let mut cmd = Command::new("cargo");
            cmd.args(["test", "--locked", "--quiet", "--jobs", &slots.to_string()])
                .env("RUST_TEST_THREADS", slots.to_string())
                .env("CARGO_TERM_COLOR", "never");
            vec![cmd]
        }
        Task::Map => {
            let mut cmd = Command::new(std::env::current_exe()?.with_file_name("aos"));
            cmd.arg("map");
            vec![cmd]
        }
    })
}
