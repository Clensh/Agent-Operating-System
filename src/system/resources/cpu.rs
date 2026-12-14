//! Cgroup accounting includes grandchildren even when they exit between
//! samples. Background activity is charged conservatively against spare CPU.
use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Copy)]
struct Reading {
    used: u64,
    throttled: u64,
}

impl Reading {
    fn at(path: &Path) -> Option<Self> {
        let fields = fs::read_to_string(path).ok()?;
        let get = |key: &str| {
            fields
                .lines()
                .find_map(|line| line.strip_prefix(key)?.trim().parse::<u64>().ok())
        };
        Some(Self {
            used: get("usage_usec ")?,
            throttled: get("nr_throttled ").unwrap_or(0),
        })
    }

    fn percent(self, old: Self, micros: u128, millicores: usize) -> Option<u32> {
        if self.throttled != old.throttled {
            return None;
        }
        let delta = self.used.checked_sub(old.used)? as u128;
        let capacity = micros.checked_mul(millicores as u128)?;
        u32::try_from((delta * 100_000).checked_div(capacity)?).ok()
    }
}

pub(crate) struct CpuSample {
    path: PathBuf,
    previous: Reading,
    since: Instant,
}

impl CpuSample {
    pub fn start() -> Option<Self> {
        let group = fs::read_to_string("/proc/self/cgroup").ok()?;
        let relative = Path::new(group.lines().find_map(|s| s.strip_prefix("0::/"))?);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        let path = Path::new("/sys/fs/cgroup").join(relative).join("cpu.stat");
        Some(Self {
            previous: Reading::at(&path)?,
            path,
            since: Instant::now(),
        })
    }

    pub fn read(&mut self, capacity_millicores: usize) -> Option<u32> {
        let next = Reading::at(&self.path)?;
        let instant = Instant::now();
        let pct = next.percent(
            self.previous,
            (instant - self.since).as_micros(),
            capacity_millicores,
        );
        self.previous = next;
        self.since = instant;
        pct
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_to_quota_and_suppress_loans_on_throttle_or_counter_reset() {
        let start = Reading {
            used: 25_000,
            throttled: 0,
        };
        let end = Reading {
            used: 55_000,
            throttled: 0,
        };
        assert_eq!(end.percent(start, 40_000, 1500), Some(50));
        assert_eq!(end.percent(start, 40_000, 500), Some(150));
        assert_eq!(start.percent(end, 40_000, 1000), None);
        assert_eq!(end.percent(start, 0, 1000), None);
        assert_eq!(
            Reading {
                throttled: 1,
                ..end
            }
            .percent(start, 40_000, 1000),
            None
        );
    }
}
