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
    blocked_us: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Load {
    pub percent: Option<u32>,
    pub can_pair: bool,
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
            blocked_us: get("throttled_usec "),
        })
    }

    fn measure(self, old: Self, micros: u128, millicores: usize) -> Option<Load> {
        let events = self.throttled.checked_sub(old.throttled)?;
        let delta = self.used.checked_sub(old.used)? as u128;
        let capacity = micros.checked_mul(millicores as u128)?;
        let percent = u32::try_from((delta * 100_000).checked_div(capacity)?).ok()?;
        // A single short quota boundary counts as a throttle. Suspend
        // normal expansion on any such event. Allow a known waiter to
        // overlap only when total throttled time is at most 5% of wall.
        let brief = self
            .blocked_us
            .zip(old.blocked_us)
            .and_then(|(next, prev)| next.checked_sub(prev))
            .is_some_and(|us| u128::from(us) * 20 <= micros);
        Some(Load {
            percent: (events == 0).then_some(percent),
            can_pair: events == 0 || brief,
        })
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

    pub fn read(&mut self, capacity_millicores: usize) -> Option<Load> {
        let next = Reading::at(&self.path)?;
        let instant = Instant::now();
        let load = next.measure(
            self.previous,
            (instant - self.since).as_micros(),
            capacity_millicores,
        );
        self.previous = next;
        self.since = instant;
        load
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
            blocked_us: Some(50),
        };
        let end = Reading {
            used: 55_000,
            throttled: 0,
            blocked_us: Some(50),
        };
        assert_eq!(end.measure(start, 40_000, 1500).unwrap().percent, Some(50));
        assert_eq!(end.measure(start, 40_000, 500).unwrap().percent, Some(150));
        assert!(start.measure(end, 40_000, 1000).is_none());
        assert!(end.measure(start, 0, 1000).is_none());
        for (blocked_us, can_pair) in [
            (Some(2050), true),
            (Some(2051), false),
            (None, false),
            (Some(0), false),
        ] {
            let current = Reading {
                throttled: 1,
                blocked_us,
                ..end
            };
            let load = current.measure(start, 40_000, 1000).unwrap();
            assert_eq!(load.percent, None);
            assert_eq!(load.can_pair, can_pair);
        }
    }
}
