//! The queue reserves the whole worker for a pipeline. Use that cgroup's
//! counters, including child processes, only while this job owns the worker.
use super::{SLICE, counter};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::Instant,
};

pub(crate) struct WorkerMeter {
    dir: PathBuf,
    baseline: u64,
    since: Instant,
    peak: Cell<u64>,
    samples: Cell<u64>,
}

impl WorkerMeter {
    pub fn start() -> Option<Self> {
        let dir = Path::new(SLICE).join("agent-worker.service");
        let group = dir.strip_prefix("/sys/fs/cgroup").ok()?.to_str()?;
        if !crate::system::counters::report("/proc/self/cgroup")
            .ok()?
            .lines()
            .any(|line| line.strip_prefix("0::/") == Some(group))
        {
            return None;
        }
        Self::at(dir)
    }

    fn at(dir: PathBuf) -> Option<Self> {
        Some(Self {
            baseline: counter(&dir, "cpu.stat", "usage_usec")?,
            since: Instant::now(),
            peak: Cell::new(0),
            samples: Cell::new(0),
            dir,
        })
    }

    pub fn sample(&self) {
        if let Some(n) = counter(&self.dir, "memory.stat", "anon") {
            self.peak.set(self.peak.get().max(n));
            self.samples.set(self.samples.get() + 1);
        }
    }

    pub fn finish(&self) -> Option<Value> {
        self.sample();
        let delta = counter(&self.dir, "cpu.stat", "usage_usec")?.checked_sub(self.baseline)?;
        Some(json!({
            "cpu_usec":delta, "wall_usec":self.since.elapsed().as_micros(),
            "peak_anonymous_bytes":(self.samples.get()>0).then(||self.peak.get()),
            "samples":self.samples.get(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn uses_job_delta_and_sampled_anonymous_memory_instead_of_lifetime_totals() {
        let tmp = tempfile::tempdir().unwrap();
        let cpu = tmp.path().join("cpu.stat");
        let memory = tmp.path().join("memory.stat");
        fs::write(&cpu, "usage_usec 7000\n").unwrap();
        let meter = WorkerMeter::at(tmp.path().into()).unwrap();
        fs::write(&memory, "anon 2400\nfile 9999\n").unwrap();
        meter.sample();
        fs::write(&cpu, "usage_usec 11500\n").unwrap();
        fs::write(&memory, "anon 1100\n").unwrap();
        let result = meter.finish().unwrap();
        assert_eq!(result["cpu_usec"], 4500);
        assert_eq!(result["peak_anonymous_bytes"], 2400);
        assert_eq!(result["samples"], 2);
        fs::write(&cpu, "usage_usec 99\n").unwrap();
        assert!(meter.finish().is_none());
    }
}
