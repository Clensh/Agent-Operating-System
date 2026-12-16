//! Opt-in private test directories. Only disposable data belongs here.
//! A memory estimate is an admission hint, never a durability guarantee.
use crate::system::Budget;
use anyhow::{Context, Result};
use std::{cell::Cell, fs::Permissions, os::unix::fs::PermissionsExt, path::Path};
use tempfile::{Builder, TempDir};
use tokio::process::Command;

#[derive(Default)]
pub(super) struct Pool {
    reserved_mib: Cell<u64>,
}

pub(super) struct Scratch<'a> {
    dir: TempDir,
    reservation: Option<(&'a Pool, u64)>,
}

impl Pool {
    pub fn open(
        &self,
        requested: Option<u64>,
        budget: Option<Budget>,
    ) -> Result<Option<Scratch<'_>>> {
        let Some(mib) = requested else {
            return Ok(None);
        };
        let mut builder = Builder::new();
        builder
            .prefix("aos-test-")
            .permissions(Permissions::from_mode(0o700));
        if let Some(base) = self.memory_dir(mib, budget)
            && let Ok(dir) = builder.tempdir_in(base)
        {
            self.reserved_mib.set(self.reserved_mib.get() + mib);
            return Ok(Some(Scratch {
                dir,
                reservation: Some((self, mib)),
            }));
        }
        // Select a backend once, before the first action with side effects.
        // Never retry a failed test on a different filesystem.
        Ok(Some(Scratch {
            dir: builder
                .tempdir()
                .context("cannot create private test directory")?,
            reservation: None,
        }))
    }

    #[cfg(any(target_os = "linux", test))]
    fn fits(&self, requested: u64, budget: Budget) -> bool {
        budget.memory_pressure_10s <= 2.
            && budget
                .command_memory_mib
                .is_some_and(|room| self.reserved_mib.get().saturating_add(requested) <= room / 4)
    }

    #[cfg(target_os = "linux")]
    fn memory_dir(&self, mib: u64, budget: Option<Budget>) -> Option<&'static Path> {
        use rustix::fs::{StatVfsMountFlags, statfs, statvfs};
        const TMPFS_MAGIC: u64 = 0x0102_1994; // linux/magic.h
        if !self.fits(mib, budget.unwrap_or_else(Budget::ci)) {
            return None;
        }
        // The worker has a size-limited private mount. Foreground Linux
        // sessions may use the host's shared tmpfs when it is executable.
        let private = Path::new("/run/agent-os-tests");
        use std::os::unix::fs::MetadataExt;
        let mounted = private
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o1777 == 0o1777);
        let (base, divisor) = if mounted {
            (private, 1)
        } else {
            (Path::new("/dev/shm"), 2)
        };
        if statfs(base).ok()?.f_type as u64 != TMPFS_MAGIC {
            return None;
        }
        let stat = statvfs(base).ok()?;
        let available = (stat.f_bavail.saturating_mul(stat.f_frsize) >> 20) / divisor;
        let need = self.reserved_mib.get() + mib;
        (need + 8 <= available
            && !stat
                .f_flag
                .intersects(StatVfsMountFlags::NOEXEC | StatVfsMountFlags::RDONLY))
        .then_some(base)
    }

    #[cfg(not(target_os = "linux"))]
    fn memory_dir(&self, _: u64, _: Option<Budget>) -> Option<&'static Path> {
        None
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        if let Some((pool, n)) = self.reservation {
            pool.reserved_mib.set(pool.reserved_mib.get() - n);
        }
    }
}

impl Scratch<'_> {
    pub fn memory(&self) -> Option<(&Path, u64)> {
        self.reservation.map(|(_, mib)| (self.dir.path(), mib))
    }

    pub fn backend(&self) -> &'static str {
        if self.reservation.is_some() {
            "tmpfs"
        } else {
            "system"
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn apply(&self, cmd: &mut Command) {
        self.set_path(cmd, self.path());
    }

    pub fn for_case(&self) -> Result<TempDir> {
        let dir = Builder::new()
            .prefix("group-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(self.dir.path())?;
        Ok(dir)
    }

    pub fn set_path(&self, cmd: &mut Command, path: &Path) {
        for name in ["TMPDIR", "TMP", "TEMP", "TEST_TMPDIR"] {
            cmd.env(name, path);
        }
        // Java doesn't consult TMPDIR on Unix. Do not override project or
        // operator options, or concatenate a custom path into JVM arguments.
        if self.reservation.is_some()
            && [
                "JDK_JAVA_OPTIONS",
                "JAVA_TOOL_OPTIONS",
                "_JAVA_OPTIONS",
                "MAVEN_OPTS",
            ]
            .iter()
            .all(|k| std::env::var_os(k).is_none())
        {
            cmd.env(
                "JAVA_TOOL_OPTIONS",
                format!("-Djava.io.tmpdir={}", path.display()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admissions_count_live_requests_and_yield_under_pressure() {
        let pool = Pool::default();
        let mut budget = Budget {
            memory_pressure_10s: 0.,
            command_memory_mib: Some(256),
            ..Budget::local()
        };
        assert!(pool.fits(64, budget));
        pool.reserved_mib.set(24);
        assert!(pool.fits(40, budget));
        assert!(!pool.fits(41, budget));
        budget.memory_pressure_10s = 3.;
        assert!(!pool.fits(1, budget));
        budget.memory_pressure_10s = 0.;
        budget.command_memory_mib = None;
        assert!(!pool.fits(1, budget));
    }
}
