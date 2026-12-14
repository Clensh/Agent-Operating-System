//! Small durable queue for explicit, named work. The worker is independent
//! of the interactive service so reconnecting or replacing the UI is safe.
mod commands;
mod runner;
mod store;
mod verification;

use anyhow::{Result, bail};
pub use runner::{execute, run_worker};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
pub use store::Store;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    CheckDiff,
    VerifyGit,
    TestRust,
    Map,
}

impl Task {
    pub fn name(self) -> &'static str {
        match self {
            Self::CheckDiff => "check_diff",
            Self::VerifyGit => "verify_git",
            Self::TestRust => "test_rust",
            Self::Map => "map",
        }
    }

    pub fn heavy(self) -> bool {
        matches!(self, Self::TestRust | Self::VerifyGit)
    }
}

impl FromStr for Task {
    type Err = anyhow::Error;
    fn from_str(name: &str) -> Result<Self> {
        match name {
            "check_diff" => Ok(Self::CheckDiff),
            "verify_git" => Ok(Self::VerifyGit),
            "test_rust" => Ok(Self::TestRust),
            "map" => Ok(Self::Map),
            _ => bail!("unrecognized task"),
        }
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
    pub output: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    pub id: String,
    pub project: String,
    pub task: Task,
}
