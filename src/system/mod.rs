mod budget;
mod capabilities;
mod capacity;
mod counters;
#[cfg(target_os = "macos")]
mod darwin;
mod file_lock;
pub(crate) use budget::Budget;
pub use capabilities::capabilities;
pub(crate) use capacity::stalls::{IoWindow, QuietIo};
pub(crate) use file_lock::FileLock;
pub mod github;
mod memory;
mod metrics;
mod mode;
pub use mode::Mode;
mod resources;
pub(crate) use capacity::{build_cap, wake::recheck};
pub use resources::resources;
pub(crate) use resources::{CommandCpu, CpuLoad, CpuSample, WorkerMeter, Workloads, slots};
pub mod t3;
pub mod terminal;
mod updates;
pub use metrics::{Metrics, Sampler};
pub(crate) use metrics::{Planning, disk};
use std::path::PathBuf;

/// Register a kernel descriptor for read readiness on the current runtime.
pub(crate) fn readable(
    fd: std::os::fd::OwnedFd,
) -> Option<tokio::io::unix::AsyncFd<std::os::fd::OwnedFd>> {
    use tokio::io::{Interest, unix::AsyncFd};
    // SAFETY: Ownership moves into AsyncFd. OwnedFd always reports the
    // same descriptor and keeps it open until it is unregistered.
    unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }.ok()
}

/// Absolute paths are configured at service start, never supplied by a client.
#[derive(Clone, Debug)]
pub struct Paths {
    pub projects: PathBuf,
    pub data: PathBuf,
    pub run: PathBuf,
    pub config: PathBuf,
    pub home: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let path = |name, default: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default))
        };
        let home = path("HOME", "/home/agent");
        Self {
            projects: home.join("Projects"),
            data: path("AOS_DATA", "/var/lib/agent-os"),
            run: path("AOS_RUNTIME", "/run/agent-os-user"),
            config: path("AOS_CONFIG", "/etc/agent-os"),
            home,
        }
    }

    pub fn database(&self) -> PathBuf {
        self.data.join("jobs.db")
    }
    pub fn desktop_state(&self) -> &'static str {
        if self.run.join("rfb.sock").exists() && self.run.join("desktop.ready").exists() {
            "running"
        } else if self.run.join("desktop.requested").exists() {
            "starting"
        } else if self.run.join("desktop.failed").exists() {
            "failed"
        } else {
            "off"
        }
    }
    pub fn draining(&self) -> bool {
        self.config.join("drain").try_exists().unwrap_or(true)
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
