//! Cgroup accounting includes grandchildren even when they exit between
//! samples. Background activity is charged conservatively against spare CPU.
use crate::system::counters;
use std::{
    path::{Component, Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Copy)]
struct Reading {
    used: u64,
    throttled: u64,
    blocked_us: Option<u64>,
    runnable_stall_us: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Load {
    pub percent: Option<u32>,
    pub can_pair: bool,
    pub contended: bool,
}

impl Reading {
    fn at(path: &Path) -> Option<Self> {
        let fields = counters::report(path).ok()?;
        let get = |key: &str| {
            fields
                .lines()
                .find_map(|line| line.strip_prefix(key)?.trim().parse::<u64>().ok())
        };
        Some(Self {
            used: get("usage_usec ")?,
            throttled: get("nr_throttled ").unwrap_or(0),
            blocked_us: get("throttled_usec "),
            runnable_stall_us: crate::system::capacity::stall(
                &path.with_file_name("cpu.pressure"),
                "some ",
            )
            .and_then(|(_, total)| total),
        })
    }

    fn stalled(self, old: Self) -> Option<u64> {
        match (self.runnable_stall_us, old.runnable_stall_us) {
            (None, None) => Some(0), // Kernel without PSI.
            (Some(now), Some(then)) => now.checked_sub(then),
            _ => None,
        }
    }

    fn throttled_us(self, old: Self) -> Option<u64> {
        self.blocked_us?.checked_sub(old.blocked_us?)
    }

    fn lost_us(self, old: Self) -> Option<u64> {
        self.used.checked_sub(old.used)?;
        let blocked = match (self.blocked_us, old.blocked_us) {
            (None, None) if self.throttled == old.throttled => 0,
            _ => {
                self.throttled.checked_sub(old.throttled)?;
                self.throttled_us(old)?
            }
        };
        // PSI and quota counters can cover the same interval.
        Some(blocked.max(self.stalled(old)?))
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
            .throttled_us(old)
            .is_some_and(|us| u128::from(us) * 20 <= micros);
        // A runnable group that lost its CPU to a neighbour is not idle.
        // Detect that within this sample, without waiting for a 10 s average.
        let contended = u128::from(self.stalled(old)?) * 5 > micros;
        Some(Load {
            percent: (events == 0).then_some(percent),
            can_pair: events == 0 || brief,
            contended,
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
        let group = counters::report("/proc/self/cgroup").ok()?;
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

    pub fn lost_us(self) -> Option<u64> {
        Reading::at(&self.path)?.lost_us(self.previous)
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
    fn stalls_can_overlap_and_must_not_be_deducted_twice() {
        let start = Reading {
            used: 100,
            throttled: 1,
            blocked_us: Some(100),
            runnable_stall_us: Some(20),
        };
        let end = Reading {
            used: 200,
            throttled: 2,
            blocked_us: Some(75_100),
            runnable_stall_us: Some(15_020),
        };
        assert_eq!(end.lost_us(start), Some(75_000));
        assert_eq!(start.lost_us(end), None);
        assert_eq!(
            Reading {
                blocked_us: None,
                ..end
            }
            .lost_us(start),
            None
        );
        assert_eq!(
            Reading {
                blocked_us: Some(200),
                ..end
            }
            .lost_us(start),
            Some(15_000)
        );
    }

    #[test]
    fn normalize_to_quota_and_suppress_loans_on_throttle_or_counter_reset() {
        let start = Reading {
            used: 25_000,
            throttled: 0,
            blocked_us: Some(50),
            runnable_stall_us: None,
        };
        let end = Reading {
            used: 55_000,
            throttled: 0,
            blocked_us: Some(50),
            runnable_stall_us: None,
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
        // Same usage, different reason for the idle time. Allow a short
        // scheduling delay, but do not lend slots to a CPU-starved group.
        let old = Reading {
            runnable_stall_us: Some(500),
            ..start
        };
        for total in [Some(0), None] {
            let reset = Reading {
                runnable_stall_us: total,
                ..end
            };
            assert!(reset.measure(old, 40_000, 1500).is_none());
        }
        assert!(old.measure(start, 40_000, 1500).is_none());
        for (total, contended) in [(Some(8500), false), (Some(8501), true)] {
            let next = Reading {
                runnable_stall_us: total,
                ..end
            };
            let load = next.measure(old, 40_000, 1500).unwrap();
            assert_eq!(load.percent, Some(50));
            assert_eq!(load.contended, contended);
            assert!(load.can_pair);
        }
    }
}
