//! Small durable queue for explicit, named work. The worker is independent
//! of the interactive service so reconnecting or replacing the UI is safe.
pub mod cli;
mod commands;
mod evidence;
mod history;
pub use evidence::evidence;
mod runner;
mod store;
mod verification;

use anyhow::{Context, Result, ensure};
pub use runner::{execute, run_worker};
use serde::{Deserialize, Serialize};
use std::os::unix::net::UnixDatagram;
pub use store::Store;
pub use verification::Report;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    CheckDiff,
    VerifyGit,
    TestRust,
    TestPython,
    TestNpm,
    Map,
    // Preserve access to history from a newer release. Never accept or run it.
    #[serde(skip_deserializing)]
    Unsupported,
}

impl Task {
    pub fn name(self) -> &'static str {
        match self {
            Self::CheckDiff => "check_diff",
            Self::VerifyGit => "verify_git",
            Self::TestRust => "test_rust",
            Self::TestPython => "test_python",
            Self::TestNpm => "test_npm",
            Self::Map => "map",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn is_test(self) -> bool {
        matches!(self, Self::TestRust | Self::TestPython | Self::TestNpm)
    }
}

#[derive(Debug, Serialize)]
pub struct Job {
    pub id: String,
    pub project: String,
    pub task: Task,
    pub state: String,
    pub created: i64,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_sha256: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    pub id: String,
    pub project: String,
    pub task: Task,
    pub expected_sha256: Option<String>,
}

impl Submit {
    fn validate(&self) -> Result<()> {
        ensure!(self.task != Task::Unsupported, "unsupported task");
        ensure!(
            uuid::Uuid::try_parse(&self.id).is_ok(),
            "invalid request id"
        );
        if let Some(hash) = &self.expected_sha256 {
            ensure!(
                self.task.is_test(),
                "only test tasks accept a Git fingerprint"
            );
            ensure!(
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "expected a lowercase Git fingerprint (SHA-256)"
            );
        }
        Ok(())
    }
}

fn workspace(paths: &crate::system::Paths, root: &std::path::Path) -> Result<String> {
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .context("missing project")?;
    ensure!(
        root.join(".git").exists()
            && crate::project::resolve(&paths.projects, name).is_ok_and(|dir| dir == root),
        "run at the Git checkout root under ~/Projects"
    );
    Ok(name.to_owned())
}

impl Store {
    /// Both local clients and the authenticated console share admission,
    /// idempotency and the same best-effort wakeup after durable commit.
    pub fn enqueue(&mut self, paths: &crate::system::Paths, req: &Submit) -> Result<Job> {
        crate::project::resolve(&paths.projects, &req.project)?;
        ensure!(!paths.draining(), "maintenance pending, queue paused");
        let job = self.submit(req)?;
        if job.state == "queued"
            && let Ok(wake) = UnixDatagram::unbound()
            && wake.set_nonblocking(true).is_ok()
        {
            let _ = wake.send_to(&[1], paths.run.join("wakeup.sock"));
        }
        Ok(job)
    }
}
