//! Cgroup telemetry for the four workspace services. Counters only, with no
//! process names, command lines or access to arbitrary paths.
mod ci;
mod cpu;
use super::{Metrics, build_cap, capacity::SLICE, now};
pub(crate) use ci::WorkerMeter;
pub(crate) use cpu::{CommandCpu, CpuSample, Load as CpuLoad};
use serde::Serialize;
use serde_json::{Value, json};
use std::{os::unix::fs::MetadataExt, path::Path, time::Instant};

const SERVICES: [&str; 4] = ["t3", "worker", "desktop", "console"];

#[derive(Default)]
pub(crate) struct Workloads {
    last: [Option<Usage>; SERVICES.len()],
}

struct Usage {
    generation: u64,
    usec: u64,
    at: Instant,
}

#[derive(Serialize)]
pub(crate) struct Workload {
    service: &'static str,
    anonymous_bytes: u64,
    tasks: u64,
    cpu_usec: u64,
    cpu_percent: Option<f64>,
    oom_kills: Option<u64>,
}

fn counter(dir: &Path, file: &str, name: &str) -> Option<u64> {
    if name.is_empty() {
        return super::counters::value(dir.join(file), |v| v.parse().ok());
    }
    let value = super::counters::report(dir.join(file)).ok()?;
    value.lines().find_map(|line| {
        let (key, n) = line.split_once(' ')?;
        (key == name).then(|| n.trim().parse().ok())?
    })
}

impl Workloads {
    pub(crate) fn sample(&mut self, cores: usize) -> Vec<Workload> {
        let base = Path::new(SLICE);
        let at = Instant::now();
        SERVICES
            .iter()
            .enumerate()
            .filter_map(|(i, &name)| {
                let path = base.join(format!("agent-{name}.service"));
                let previous = self.last[i].take();
                let generation = path.metadata().ok()?.ino();
                let usec = counter(&path, "cpu.stat", "usage_usec")?;
                let usage = Usage {
                    generation,
                    usec,
                    at,
                };
                let cpu_percent = previous.and_then(|before| usage.share(before, cores));
                self.last[i] = Some(usage);
                Some(Workload {
                    service: name,
                    anonymous_bytes: counter(&path, "memory.stat", "anon")?,
                    tasks: counter(&path, "pids.current", "")?,
                    cpu_usec: usec,
                    cpu_percent,
                    oom_kills: counter(&path, "memory.events", "oom_kill"),
                })
            })
            .collect()
    }
}

impl Usage {
    fn share(&self, before: Self, cores: usize) -> Option<f64> {
        let elapsed = self.at.checked_duration_since(before.at)?.as_secs_f64();
        if self.generation != before.generation || !(0.05..=5.).contains(&elapsed) {
            return None;
        }
        let busy = self.usec.checked_sub(before.usec)? as f64;
        Some((busy / (10_000. * elapsed * cores.max(1) as f64)).min(100.))
    }
}

pub(crate) fn slots(metrics: &Metrics) -> usize {
    if metrics.restriction().is_some() {
        0
    } else {
        metrics.parallelism().min(build_cap())
    }
}

pub fn resources(root: &Path) -> Value {
    super::Planning::sample(root).resources()
}

impl super::Planning {
    pub(crate) fn resources(self) -> Value {
        let Self { worker: m, local } = self;
        let services = Workloads::default().sample(m.cores);
        let mode = super::Paths::from_env().mode();
        json!({
            "at":now(), "roles":mode, "local":local, "build_slots":if mode.ci {slots(&m)}else{0},
            "build_task_slots":m.build_tasks,"build_cpu_quota_millicores":m.build_millicores, "restriction":m.restriction(),"script_restriction":m.script_restriction(),
            "ci_restriction":m.ci_restriction(),
            "workspace_free_bytes":m.disk_free,"host_free_bytes":m.host_free,
            "available_memory_bytes":m.mem_free,"build_memory_bytes":m.build_memory,
            "cpu_cores":m.cores, "load_1m":super::metrics::load(), "memory_pressure_10s":m.memory_pressure,
            "io_pressure_10s":m.io_pressure,"services":services,
            "note":"Local limits apply to foreground commands. Build slots estimate capacity in the verification queue. CPU microseconds are cumulative per service. Anonymous memory excludes file cache."
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn cpu_share_scales_by_cores_and_discards_restarts_and_stale_samples() {
        let at = Instant::now();
        let now = Usage {
            generation: 3,
            usec: 1_400_000,
            at,
        };
        let prev = |generation, usec, seconds| Usage {
            generation,
            usec,
            at: at - Duration::from_secs(seconds),
        };
        assert_eq!(now.share(prev(3, 400_000, 2), 2), Some(25.));
        assert_eq!(now.share(prev(2, 400_000, 2), 2), None);
        assert_eq!(now.share(prev(3, 2_000_000, 2), 2), None);
        assert_eq!(now.share(prev(3, 0, 10), 2), None);
    }
}
