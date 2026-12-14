//! The operator changes one root-owned symlink. No daemon or watcher is needed.
use super::Paths;
use serde::Serialize;
use std::{fs, io};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Mode {
    pub mode: &'static str,
    pub agents: bool,
    pub ci: bool,
}

impl Mode {
    const BOTH: Self = Self {
        mode: "both",
        agents: true,
        ci: true,
    };
    const UNKNOWN: Self = Self {
        mode: "unknown",
        agents: false,
        ci: false,
    };
}

impl Paths {
    pub fn mode(&self) -> Mode {
        let path = self.config.join("mode");
        let target = match fs::read_link(path) {
            Ok(name) => name,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && matches!(self.config.join("modes").try_exists(), Ok(false)) =>
            {
                return Mode::BOTH;
            }
            _ => return Mode::UNKNOWN,
        };
        let mode = match target.to_str() {
            Some("modes/agents") => Mode {
                mode: "agents",
                ci: false,
                agents: true,
            },
            Some("modes/ci") => Mode {
                mode: "ci",
                agents: false,
                ci: true,
            },
            Some("modes/both") => Mode::BOTH,
            _ => return Mode::UNKNOWN,
        };
        // Validate the same target we read, even across a concurrent switch.
        let dir = self.config.join(target);
        if dir.join("agents").is_file() != mode.agents || dir.join("ci").is_file() != mode.ci {
            return Mode::UNKNOWN;
        }
        mode
    }

    /// Keep a durable enqueue or desktop request from crossing a mode switch.
    pub(crate) fn admission(&self) -> io::Result<Option<fs::File>> {
        match fs::File::open(self.config.join("modes")) {
            Ok(lock) => {
                lock.try_lock_shared().map_err(io::Error::from)?;
                Ok(Some(lock))
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn activity(&self) -> anyhow::Result<super::t3::Activity> {
        let mode = self.mode();
        anyhow::ensure!(mode.agents || mode.ci, "unknown operating mode");
        if mode.agents {
            Ok(super::t3::activity(&self.home)?)
        } else {
            Ok(super::t3::Activity {
                threads: 0,
                active: 0,
                sessions: 0,
            })
        }
    }
}
