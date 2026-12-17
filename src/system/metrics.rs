use super::capacity::{Limits, MIB, wake};
use super::{Budget, memory};
use serde::Serialize;
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::time::Instant;

pub(super) const BUILD_MEMORY: u64 = 640 * MIB;
pub(super) const MIN_TASKS: u64 = 12;
pub(super) const CI_MEMORY: u64 = 64 * MIB;

#[derive(Clone, Copy, Default, Serialize, Debug)]
pub struct Metrics {
    pub cpu: Option<f64>,
    pub cores: usize,
    pub load: f64,
    pub mem_total: u64,
    pub mem_free: u64,
    pub build_memory: Option<u64>,
    pub build_tasks: Option<u64>,
    pub build_millicores: Option<usize>,
    pub disk_total: u64,
    pub disk_free: u64,
    pub host_free: u64,
    pub read_bps: u64,
    pub write_bps: u64,
    pub uptime: u64,
    pub memory_pressure: f64,
    pub io_pressure: f64,
}

impl Metrics {
    pub fn restriction(&self) -> Option<&'static str> {
        self.check_headroom(BUILD_MEMORY)
    }

    pub(crate) fn script_restriction(&self) -> Option<&'static str> {
        // Leave host reserves, PID limits and pressure checks unchanged.
        // A small interpreter can still run when just its service is capped.
        self.check_headroom(320 * MIB)
    }

    pub(crate) fn ci_restriction(&self) -> Option<&'static str> {
        // Keep a minimum for the worker itself. Each pipeline separately
        // charges every command, including the default memory allocation.
        self.check_headroom(CI_MEMORY)
    }

    fn check_headroom(&self, minimum: u64) -> Option<&'static str> {
        if self.disk_free < 768 * MIB || self.host_free < 2048 * MIB {
            Some("Low disk space")
        } else if self.mem_free < 640 * MIB || self.memory_pressure > 5. {
            Some("Memory pressure")
        } else if self.build_memory.is_some_and(|bytes| bytes < minimum) {
            Some("Low memory in the agent workspace")
        } else if self
            .build_tasks
            .is_some_and(|remaining| remaining < MIN_TASKS)
        {
            Some("Low process headroom in the agent workspace")
        } else if self.io_pressure > 15. {
            Some("Storage busy")
        } else {
            None
        }
    }

    pub fn parallelism(&self) -> usize {
        let host = self.mem_free.saturating_sub(512 * MIB);
        let memory_jobs = host.min(self.build_memory.unwrap_or(host)) / BUILD_MEMORY;
        // Cgroup weights protect interactive work when it becomes runnable.
        let cpu_jobs = self.cores;
        let threads = self.build_tasks.map_or(64, |n| (n / MIN_TASKS) as usize);
        let quota = self.build_millicores.map_or(64, |m| m.div_ceil(1000));
        let slots = cpu_jobs.min(memory_jobs as usize).min(threads).min(quota);
        if self.memory_pressure > 2. || self.io_pressure > 5. {
            slots.div_ceil(2).clamp(1, 8)
        } else {
            slots.clamp(1, 64)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn read(path: &str) -> String {
    super::counters::report(path).unwrap_or_default()
}
pub(crate) fn disk(path: &Path) -> rustix::io::Result<(u64, u64)> {
    let stat = rustix::fs::statvfs(path)?;
    Ok((
        stat.f_blocks.saturating_mul(stat.f_frsize),
        stat.f_bavail.saturating_mul(stat.f_frsize),
    ))
}

pub(super) fn load() -> f64 {
    #[cfg(target_os = "macos")]
    let load = super::darwin::load();
    #[cfg(not(target_os = "macos"))]
    let load = read("/proc/loadavg")
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok());
    load.unwrap_or_default()
}

// Resource and capability tools return queue and local limits together.
// Read common host inputs once and skip network counters and uptime.
#[derive(Clone, Copy)]
pub(crate) struct Planning {
    pub local: Budget,
    pub worker: Metrics,
}

impl Planning {
    pub fn sample(workspace: &Path) -> Self {
        let (local, worker) = Limits::local_and_worker();
        let mem = memory::sample();
        let local = Budget::local_at(local, mem.available);
        let worker = Sampler::default().admission(workspace, worker, mem);
        Self { local, worker }
    }
}

#[derive(Default)]
pub struct Sampler {
    cpu: Option<(u64, u64)>,
    #[cfg(not(target_os = "macos"))]
    previous: Option<(u64, u64, Instant)>,
}

impl Sampler {
    pub(crate) fn measure_worker(&mut self, workspace: &Path) -> (Metrics, wake::Sample) {
        let mut sample = wake::Sample::default();
        let metrics = self.admission(workspace, Limits::admission(&mut sample), memory::sample());
        (metrics, sample)
    }

    // The idle console retains a real one-second CPU and memory trace.
    // Avoid service, disk, network and pressure queries until a consumer asks.
    pub(crate) fn vitals(&mut self) -> Metrics {
        self.vitals_at(memory::sample())
    }

    fn vitals_at(&mut self, mem: memory::Memory) -> Metrics {
        #[cfg(target_os = "macos")]
        let busy = super::darwin::ticks().and_then(|(total, idle)| self.cpu_delta(total, idle));
        #[cfg(not(target_os = "macos"))]
        let cpu = read("/proc/stat");
        Metrics {
            #[cfg(target_os = "macos")]
            cpu: busy,
            #[cfg(not(target_os = "macos"))]
            cpu: self.cpu_sample(&cpu),
            #[cfg(target_os = "macos")]
            cores: super::budget::affinity(),
            #[cfg(not(target_os = "macos"))]
            cores: cpu
                .lines()
                .filter(|l| {
                    l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
                })
                .count()
                .max(1),
            mem_total: mem.total.unwrap_or_default(),
            mem_free: mem.available.unwrap_or_default(),
            ..Default::default()
        }
    }

    // Both paths need the same admission checks. Only the console needs
    // uptime, load and traffic, even while the worker is waiting for room.
    fn admission(&mut self, workspace: &Path, worker: Limits, mem: memory::Memory) -> Metrics {
        let (disk_total, disk_free) = disk(workspace).unwrap_or_default();
        Metrics {
            build_memory: worker.memory,
            build_tasks: worker.tasks,
            build_millicores: worker.millicores,
            disk_total,
            disk_free,
            host_free: disk(Path::new("/")).unwrap_or_default().1,
            memory_pressure: worker.memory_pressure,
            io_pressure: worker.io_pressure,
            ..self.vitals_at(mem)
        }
    }

    #[cfg(target_os = "macos")]
    pub fn measure(&mut self, workspace: &Path) -> Metrics {
        Metrics {
            load: load(),
            uptime: super::darwin::uptime().unwrap_or_default(),
            ..self.admission(workspace, Limits::worker(false), memory::sample())
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn measure(&mut self, workspace: &Path) -> Metrics {
        let mut m = Metrics {
            load: load(),
            uptime: read("/proc/uptime")
                .split('.')
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            ..self.admission(workspace, Limits::worker(false), memory::sample())
        };
        // Aggregate only non-loopback interfaces visible to this workspace.
        let (rx, tx) = read("/proc/net/dev")
            .lines()
            .filter_map(|line| {
                let (nic, rest) = line.split_once(':')?;
                if nic.trim() == "lo" {
                    return None;
                }
                let mut fields = rest.split_whitespace();
                Some((
                    fields.next()?.parse::<u64>().ok()?,
                    fields.nth(7)?.parse::<u64>().ok()?,
                ))
            })
            .fold((0, 0), |(r, w), (a, b)| (r + a, w + b));
        let now = Instant::now();
        if let Some((r, w, last)) = self.previous.replace((rx, tx, now)) {
            let time = now.duration_since(last).as_secs_f64().max(0.001);
            m.read_bps = (rx.saturating_sub(r) as f64 / time) as u64;
            m.write_bps = (tx.saturating_sub(w) as f64 / time) as u64;
        }
        m
    }

    #[cfg(any(test, not(target_os = "macos")))]
    fn cpu_sample(&mut self, stat: &str) -> Option<f64> {
        // guest and guest_nice duplicate time already included in user/nice.
        let mut fields = stat.lines().next()?.split_ascii_whitespace();
        if fields.next()? != "cpu" {
            return None;
        }
        let mut ticks = [0u64; 8];
        let mut count = 0;
        for (out, value) in ticks.iter_mut().zip(fields) {
            *out = value.parse().ok()?;
            count += 1;
        }
        if count < 5 {
            return None;
        }
        let total = ticks.into_iter().try_fold(0u64, u64::checked_add)?;
        self.cpu_delta(total, ticks[3] + ticks[4])
    }

    fn cpu_delta(&mut self, total: u64, idle: u64) -> Option<f64> {
        let (old_total, old_idle) = self.cpu.replace((total, idle))?;
        let elapsed = total.checked_sub(old_total)?;
        let idle = idle.checked_sub(old_idle)?;
        (elapsed > 0).then(|| 100. * elapsed.saturating_sub(idle) as f64 / elapsed as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_deltas_exclude_duplicate_guest_and_handle_resets() {
        let mut s = Sampler::default();
        assert_eq!(s.cpu_sample("cpu  1 0 0 7 0 0 0 0 0 0"), None);
        assert_eq!(s.cpu_sample("cpu  3 0 0 12 3 0 0 0 2 0"), Some(20.));
        assert_eq!(s.cpu_sample("cpu  0 0 0 1 0 0 0 0"), None);
        // Missing or overflowing counters do not poison the next baseline.
        assert_eq!(s.cpu_sample("cpu0 2 0 0 3 0"), None);
        assert_eq!(s.cpu_sample("cpu 2 0 0 3"), None);
        assert_eq!(s.cpu_sample("cpu 0 0 0 18446744073709551615 1"), None);
        assert_eq!(s.cpu_sample("cpu 2 0 0 3 0"), Some(50.));
        assert_eq!(s.cpu_sample("cpu 8 0 0 1 0"), None);
    }
    #[test]
    fn admission_reserves_space_for_the_host_and_interactive_work() {
        let mut m = Metrics {
            disk_free: 1024 * MIB,
            host_free: 2048 * MIB,
            mem_free: 4096 * MIB,
            cores: 2,
            ..Default::default()
        };
        assert!(m.restriction().is_none());
        assert_eq!(m.parallelism(), 2);
        m.build_millicores = Some(1500);
        assert_eq!(m.parallelism(), 2);
        m.build_millicores = Some(500);
        assert_eq!(m.parallelism(), 1);
        m.build_millicores = None;
        m.cores = 24;
        assert_eq!(m.parallelism(), 5);
        m.build_memory = Some(1700 * MIB);
        assert_eq!(m.parallelism(), 2);
        m.build_memory = Some(512 * MIB);
        assert!(m.restriction().is_some());
        assert!(m.script_restriction().is_none());
        m.build_memory = Some(319 * MIB);
        assert!(m.script_restriction().is_some());
        m.build_memory = None;
        m.host_free -= 1;
        assert!(m.restriction().is_some());
        m.host_free += 1;
        m.memory_pressure = 8.;
        assert!(m.restriction().is_some());
        assert!(m.script_restriction().is_some());
    }
}
