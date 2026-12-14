//! Foreground commands live in the caller's cgroup. The durable worker may
//! have entirely different limits. Never size a local build from host RAM alone.
use super::capacity::stalls::IoWindow;
use super::capacity::{Limits, MIB, pressure};
use serde::Serialize;
use std::{fs, path::Path};

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct Budget {
    pub cpu_millicores: usize,
    /// CI can share a fractional core across runnable tasks. Reservations
    /// expressed in millicores always use the precise quota above.
    pub share_cpu_remainder: bool,
    pub memory_available_bytes: Option<u64>,
    pub task_slots: Option<u64>,
    pub memory_pressure_10s: f64,
    pub io_pressure_10s: f64,
    pub read_parallelism: usize,
    pub command_parallelism: usize,
    pub hinted_parallelism: usize,
    pub command_memory_mib: Option<u64>,
}

pub(super) fn affinity() -> usize {
    #[cfg(target_os = "linux")]
    if let Ok(set) = rustix::thread::sched_getaffinity(None) {
        return (set.count() as usize).max(1);
    }
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

impl Budget {
    pub fn local() -> Self {
        Self::sample(8, Limits::current(), false)
    }

    pub fn ci() -> Self {
        Self::sample(64, Limits::current(), true)
    }

    pub fn tests(window: &mut IoWindow) -> (Self, bool) {
        let mut limits = Limits::current();
        let recovery = window.max_lanes(limits.io_stalls).filter(|_| {
            limits.io_pressure > 5. && limits.io_pressure <= 10. && limits.memory_pressure <= 2.
        });
        // This estimate is private to the suite. Never change host telemetry
        // or relax memory, CPU or process limits during a recovery.
        if recovery.is_some() {
            limits.io_pressure = 0.;
        }
        (
            Self::sample(recovery.unwrap_or(64), limits, true),
            recovery.is_some(),
        )
    }

    pub fn worker() -> Self {
        let mut limits = Limits::worker();
        limits.io_pressure = limits
            .io_pressure
            .max(pressure(Path::new("/proc/pressure/io")));
        limits.memory_pressure = limits
            .memory_pressure
            .max(pressure(Path::new("/proc/pressure/memory")));
        Self::sample(64, limits, true)
    }

    fn sample(ceiling: usize, limits: Limits, share: bool) -> Self {
        let host = fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
            let line = s.lines().find(|line| line.starts_with("MemAvailable:"))?;
            line.split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        });
        Self::with_ceiling(limits, host, affinity(), ceiling, share)
    }

    #[cfg(test)]
    fn compute(l: Limits, host: Option<u64>, cores: usize) -> Self {
        Self::with_ceiling(l, host, cores, 8, false)
    }

    fn with_ceiling(
        l: Limits,
        host: Option<u64>,
        cores: usize,
        ceiling: usize,
        share: bool,
    ) -> Self {
        let cpu_millicores = l.millicores.unwrap_or(usize::MAX).min(cores * 1000);
        let memory_available_bytes = host.into_iter().chain(l.memory).min();
        // Leave some space for other activity even if only the host has a cap.
        // On tiny delegated services use a proportional reserve instead.
        let usable = host
            .map(|n| n.saturating_sub((n / 4).min(512 * MIB)))
            .into_iter()
            .chain(l.memory.map(|n| n.saturating_sub((n / 4).min(128 * MIB))))
            .min();
        let memory = usable.map(|bytes| bytes / MIB);
        let max_procs = l
            .tasks
            .map_or(usize::MAX, |n| n.saturating_sub(2) as usize / 4);
        let pressure = l.memory_pressure > 2. || l.io_pressure > 5.;
        let share_cpu_remainder =
            share && cpu_millicores > 1000 && !cpu_millicores.is_multiple_of(1000) && !pressure;
        let cap = |n: usize, mib, lanes: usize| {
            let slots = memory.map_or(n, |size| (size / mib) as usize);
            let ceiling = if pressure { 1 } else { n };
            lanes.min(slots).min(max_procs).clamp(1, ceiling)
        };
        Self {
            cpu_millicores,
            share_cpu_remainder,
            memory_available_bytes,
            task_slots: l.tasks,
            memory_pressure_10s: l.memory_pressure,
            io_pressure_10s: l.io_pressure,
            read_parallelism: cap(4, 48, cpu_millicores / 1000),
            command_parallelism: cap(
                ceiling,
                128,
                cpu_millicores / 1000 + usize::from(share_cpu_remainder),
            ),
            // Even explicitly tiny I/O reservations need process space.
            hinted_parallelism: max_procs
                .min(memory.map_or(ceiling, |n| (n / 16) as usize))
                .clamp(1, if pressure { 1 } else { ceiling }),
            command_memory_mib: memory,
        }
    }
}

impl Limits {
    pub(super) fn current() -> Self {
        let mut limits = Self {
            memory_pressure: pressure(Path::new("/proc/pressure/memory")),
            ..Default::default()
        };
        limits.observe_io(0, Path::new("/proc/pressure/io"));
        let Ok(group) = fs::read_to_string("/proc/self/cgroup") else {
            return limits;
        };
        let Some(path) = group.lines().find_map(|s| s.strip_prefix("0::/")) else {
            return limits;
        };
        limits.hierarchy(Path::new("/sys/fs/cgroup"), Path::new(path));
        limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budgets_follow_nested_caps_and_pressure_without_disabling_one_light_task() {
        let host = Some(64 * 1024 * MIB);
        let limits = Limits::default();
        let local = |l| Budget::compute(l, host, 32);
        assert_eq!(local(limits).command_parallelism, 8);
        let tiny = local(Limits {
            memory: Some(80 * MIB),
            ..limits
        });
        assert_eq!(tiny.command_memory_mib, Some(60));
        assert_eq!(tiny.command_parallelism, 1);
        assert_eq!(
            local(Limits {
                tasks: Some(10),
                ..limits
            })
            .command_parallelism,
            2
        );
        assert_eq!(
            local(Limits {
                millicores: Some(250),
                ..limits
            })
            .read_parallelism,
            1
        );
        assert_eq!(
            local(Limits {
                millicores: Some(2500),
                ..limits
            })
            .command_parallelism,
            2
        );
        assert_eq!(
            local(Limits {
                io_pressure: 8.,
                ..limits
            })
            .command_parallelism,
            1
        );
        assert_eq!(
            Budget::compute(limits, Some(132 * MIB), 64).command_parallelism,
            1
        );
        assert_eq!(Budget::compute(limits, None, 2).command_parallelism, 2);
    }
}
