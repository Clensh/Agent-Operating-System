//! Foreground commands live in the caller's cgroup. The durable worker may
//! have entirely different limits. Never size a local build from host RAM alone.
use super::capacity::stalls::{IoWindow, QuietIo};
use super::capacity::{Limits, MIB};
use super::counters;
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct Budget {
    pub cpu_millicores: usize,
    /// Longest period minus quota for one continuously runnable thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subcore_gap_us: Option<u64>,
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

fn fractional(millicores: usize) -> bool {
    millicores > 1000 && !millicores.is_multiple_of(1000)
}

fn cpu_slots(millicores: usize, share: bool) -> usize {
    (millicores / 1000 + usize::from(share)).max(1)
}

fn pressure_limit(memory: f64, io: f64) -> Option<&'static str> {
    if memory > 2. {
        Some("memory_pressure")
    } else if io > 5. {
        Some("io_pressure")
    } else {
        None
    }
}

fn process_limit(tasks: Option<u64>) -> usize {
    tasks.map_or(usize::MAX, |n| n.saturating_sub(2) as usize / 4)
}

// Even small reservations need process space and at least 16 MiB per command.
fn hint_limit(processes: usize, memory: Option<u64>) -> usize {
    processes
        .min(memory.map_or(usize::MAX, |mib| (mib / 16) as usize))
        .max(1)
}

impl Budget {
    pub(crate) fn pressure_limit(&self) -> Option<&'static str> {
        pressure_limit(self.memory_pressure_10s, self.io_pressure_10s)
    }

    /// A pressure reading expires. Keep the original process and memory
    /// envelope, the current pressure cap and the current command limit.
    pub(crate) fn hints_after(&self, initial: Self) -> usize {
        let start = if initial.pressure_limit().is_some() {
            hint_limit(
                process_limit(initial.task_slots),
                initial.command_memory_mib,
            )
        } else {
            initial.hinted_parallelism
        };
        start.min(self.hinted_parallelism)
    }

    /// One half of the quota, rounded down. Never go below the ordinary
    /// 250m worker floor or risk losing over a tenth of the shortest sample
    /// to a single quota pause. A missing period is not evidence of room.
    pub(crate) fn pair_millicores(self) -> Option<u16> {
        ((500..1000).contains(&self.cpu_millicores) && self.subcore_gap_us? <= 100_000)
            .then_some((self.cpu_millicores / 2) as u16)
    }

    /// Restore automatic sharing only when the initial quota itself
    /// allowed it and current CI policy still offers a fractional slot.
    pub(crate) fn shares_after(&self, initial: Self) -> bool {
        self.share_cpu_remainder
            && (initial.share_cpu_remainder
                || (initial.pressure_limit().is_some() && fractional(initial.cpu_millicores)))
    }

    /// A suite charges each group by its own estimate. Apply the same
    /// CPU, pressure, task and 16 MiB minimum as other hinted commands,
    /// without also charging the generic 128 MiB estimate per command.
    pub(crate) fn group_parallelism(&self) -> usize {
        self.hinted_parallelism
            .min(cpu_slots(self.cpu_millicores, self.share_cpu_remainder))
    }

    pub fn local() -> Self {
        Self::sample(8, Limits::current(), false)
    }

    pub fn ci() -> Self {
        Self::sample(64, Limits::current(), true)
    }

    pub(crate) fn pools(window: &mut QuietIo) -> (Self, bool) {
        let limits = Limits::for_pools();
        let quiet = window.observe(&limits, std::time::Instant::now());
        (Self::sample(64, limits, true), quiet)
    }

    pub(crate) fn quiet_worker_limit(&self) -> Option<usize> {
        (self.pressure_limit() == Some("io_pressure") && self.io_pressure_10s <= 10.)
            .then(|| hint_limit(process_limit(self.task_slots), self.command_memory_mib).min(4))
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

    // Reuse the worker's admission sample when an idle queue is held.
    pub(crate) fn queued(m: &super::Metrics) -> Self {
        let limits = Limits {
            memory: m.build_memory,
            tasks: m.build_tasks,
            millicores: m.build_millicores,
            memory_pressure: m.memory_pressure,
            io_pressure: m.io_pressure,
            ..Default::default()
        };
        Self::with_ceiling(limits, Some(m.mem_free), affinity(), 64, true)
    }

    pub(crate) fn worker_room(&self) -> bool {
        self.memory_available_bytes
            .is_none_or(|b| b >= super::metrics::CI_MEMORY)
            && self
                .task_slots
                .is_none_or(|n| n >= super::metrics::MIN_TASKS)
    }

    pub fn worker() -> Self {
        Self::sample(64, Limits::worker(false), true)
    }

    // Only for ruling out waits which cannot succeed. Never admit work
    // using total memory or process ceilings.
    pub fn ci_ceiling(worker: bool) -> Self {
        Self::with_ceiling(
            if worker {
                Limits::worker(true)
            } else {
                Limits::maximum()
            },
            Self::host_memory("MemTotal:"),
            affinity(),
            64,
            true,
        )
    }

    fn host_memory(key: &str) -> Option<u64> {
        counters::report("/proc/meminfo").ok().and_then(|s| {
            let line = s.lines().find(|line| line.starts_with(key))?;
            line.split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        })
    }

    fn sample(ceiling: usize, limits: Limits, share: bool) -> Self {
        Self::with_ceiling(
            limits,
            Self::host_memory("MemAvailable:"),
            affinity(),
            ceiling,
            share,
        )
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
        let max_procs = process_limit(l.tasks);
        let pressure = pressure_limit(l.memory_pressure, l.io_pressure).is_some();
        let share_cpu_remainder = share && fractional(cpu_millicores) && !pressure;
        let cap = |n: usize, mib, lanes: usize| {
            let slots = memory.map_or(n, |size| (size / mib) as usize);
            let ceiling = if pressure { 1 } else { n };
            lanes.min(slots).min(max_procs).clamp(1, ceiling)
        };
        Self {
            cpu_millicores,
            subcore_gap_us: l.subcore_gap_us,
            share_cpu_remainder,
            memory_available_bytes,
            task_slots: l.tasks,
            memory_pressure_10s: l.memory_pressure,
            io_pressure_10s: l.io_pressure,
            read_parallelism: cap(4, 48, cpu_millicores / 1000),
            command_parallelism: cap(ceiling, 128, cpu_slots(cpu_millicores, share_cpu_remainder)),
            hinted_parallelism: if pressure {
                1
            } else {
                hint_limit(max_procs, memory).min(ceiling)
            },
            command_memory_mib: memory,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_short_known_pause_and_two_quarter_slots_qualify_for_a_pair() {
        let slot = |quota, pause| {
            Budget::compute(
                Limits {
                    millicores: Some(quota),
                    subcore_gap_us: pause,
                    ..Limits::default()
                },
                None,
                2,
            )
            .pair_millicores()
        };
        assert_eq!(slot(499, Some(50_100)), None);
        assert_eq!(slot(500, Some(50_000)), Some(250));
        assert_eq!(slot(751, Some(24_900)), Some(375));
        assert_eq!(slot(999, Some(100_000)), Some(499));
        assert_eq!(slot(1000, Some(0)), None);
        assert_eq!(slot(500, None), None);
        assert_eq!(slot(500, Some(100_001)), None);
    }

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
