//! Estimate room for a new build at both the service and the enclosing slice.
//! The kernel's limits remain authoritative. Do not count resident file cache
//! twice, or a completed build can prevent the next one from ever starting.
use super::counters;
#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
pub(super) mod stalls;
pub(super) mod wake;

pub(super) const MIB: u64 = 1 << 20;
pub(super) const SLICE: &str = "/sys/fs/cgroup/agentos.slice";

pub(super) const CGROUP_ROOT: &str = "/sys/fs/cgroup";

fn clean_path(relative: &Path) -> bool {
    relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub(super) fn current_group() -> Option<PathBuf> {
    let group = counters::report("/proc/self/cgroup").ok()?;
    let relative = Path::new(group.lines().find_map(|s| s.strip_prefix("0::/"))?);
    clean_path(relative).then(|| relative.to_owned())
}

fn clean_cache(stat: &str) -> u64 {
    let mut file = 0u64;
    let mut busy = 0u64;
    for line in stat.lines() {
        let Some((kind, value)) = line.split_once(' ') else {
            continue;
        };
        match kind {
            "file" => file = value.parse().unwrap_or_default(),
            "shmem" | "file_dirty" | "file_writeback" | "file_mapped" => {
                busy = busy.saturating_add(value.parse().unwrap_or(u64::MAX));
            }
            _ => {}
        }
    }
    file.saturating_sub(busy)
}

fn number(path: &Path, key: &str) -> Option<u64> {
    counters::value(path.join(key), |v| v.parse().ok())
}

fn ceiling(path: &Path) -> Option<u64> {
    ["memory.high", "memory.max"]
        .iter()
        .filter_map(|&key| number(path, key))
        .min()
}

// Return both the estimated free space and the raw usage from this read.
fn headroom(path: &Path) -> Option<(u64, u64)> {
    let ceiling = ceiling(path)?;
    let used = number(path, "memory.current")?;
    let cached = counters::report(path.join("memory.stat")).map_or(0, |stat| clean_cache(&stat));
    Some((ceiling.saturating_sub(used.saturating_sub(cached)), used))
}

pub(super) fn stall(path: &Path, kind: &str) -> Option<(f64, Option<u64>)> {
    stall_fields(&counters::report(path).ok()?, kind)
}

fn stall_fields(data: &str, kind: &str) -> Option<(f64, Option<u64>)> {
    let fields = data.lines().find_map(|line| line.strip_prefix(kind))?;
    let value = |key| {
        fields
            .split_ascii_whitespace()
            .find_map(|s| s.strip_prefix(key))
    };
    let avg = value("avg10=")?.parse().ok()?;
    Some((avg, value("total=").and_then(|s| s.parse().ok())))
}

fn pressure(path: &Path) -> f64 {
    stall(path, "full ").map_or(0., |(avg, _)| avg)
}

fn quota(s: &str) -> Option<(usize, u64)> {
    let mut fields = s.split_whitespace();
    let micros = fields.next()?.parse::<u64>().ok()?;
    let period = fields.next()?.parse::<u64>().ok()?;
    let millis = micros.checked_mul(1000)?.checked_div(period)?;
    Some((
        usize::try_from(millis.max(1)).ok()?,
        period.saturating_sub(micros),
    ))
}

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Limits {
    pub memory: Option<u64>,
    pub tasks: Option<u64>,
    pub millicores: Option<usize>,
    pub subcore_gap_us: Option<u64>,
    pub memory_pressure: f64,
    pub io_pressure: f64,
    pub io_stalls: stalls::Counters,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Measure {
    Ceiling,
    Live,
    Pool,
}

impl Limits {
    fn base(mode: Measure) -> Self {
        if mode == Measure::Ceiling {
            return Self::default();
        }
        let mut limits = Self {
            memory_pressure: pressure(Path::new("/proc/pressure/memory")),
            ..Default::default()
        };
        limits.observe_io(0, Path::new("/proc/pressure/io"), mode);
        limits
    }

    fn observe_io(&mut self, level: usize, path: &Path, mode: Measure) {
        if let Ok(data) = counters::report(path)
            && let Some((avg, full)) = stall_fields(&data, "full ")
        {
            self.io_pressure = self.io_pressure.max(avg);
            // Launch decisions fix the worker count. Include partial stalls
            // in that short window, even while a sibling can make progress.
            // Live suites use the full-stall counter as before.
            let total = if mode == Measure::Pool {
                full.and_then(|all| stall_fields(&data, "some ")?.1.filter(|&any| any >= all))
            } else {
                full
            };
            self.io_stalls.add(level, total);
        } else if mode == Measure::Pool {
            self.io_stalls.add(level, None);
        }
    }

    // At every level subtract the usage of that same cgroup. Sibling usage
    // matters at an ancestor, and must never be subtracted from the child twice.
    fn hierarchy(
        &mut self,
        mount: &Path,
        relative: &Path,
        mode: Measure,
        mut watch: Option<&mut wake::Sample>,
    ) {
        if !clean_path(relative) {
            return;
        }
        for (i, suffix) in relative.ancestors().enumerate() {
            let path = mount.join(suffix);
            let tasks = number(&path, "pids.max");
            if let Some((cpu, gap)) = counters::value(path.join("cpu.max"), quota) {
                self.millicores = Some(cpu.min(self.millicores.unwrap_or(cpu)));
                // A looser parent can still halt a runnable thread for
                // longer than the child quota's entire refill period.
                if cpu < 1000 {
                    self.subcore_gap_us = self.subcore_gap_us.max(Some(gap));
                }
            }
            if mode == Measure::Ceiling {
                self.tasks = self.tasks.into_iter().chain(tasks).min();
                self.memory = self.memory.into_iter().chain(ceiling(&path)).min();
                continue;
            }
            if let Some(max) = tasks
                && let Some(n) = number(&path, "pids.current")
            {
                let free = max.saturating_sub(n);
                if self.tasks.is_none_or(|old| free < old) {
                    self.tasks = Some(free);
                    if let Some(sample) = watch.as_deref_mut() {
                        sample.tasks(&path, n);
                    }
                }
            }
            if let Some((free, n)) = headroom(&path)
                && self.memory.is_none_or(|old| free < old)
            {
                self.memory = Some(free);
                if let Some(sample) = watch.as_deref_mut() {
                    sample.memory(&path, n);
                }
            }
            self.memory_pressure = self
                .memory_pressure
                .max(pressure(&path.join("memory.pressure")));
            self.observe_io(i + 1, &path.join("io.pressure"), mode);
        }
    }

    pub(super) fn current() -> Self {
        Self::for_process(Measure::Live, None)
    }

    pub(super) fn for_pools() -> Self {
        Self::for_process(Measure::Pool, None)
    }

    pub(super) fn maximum() -> Self {
        Self::for_process(Measure::Ceiling, None)
    }

    pub(super) fn admission(sample: &mut wake::Sample) -> Self {
        Self::for_process(Measure::Live, Some(sample))
    }

    fn for_process(mode: Measure, watch: Option<&mut wake::Sample>) -> Self {
        if cfg!(target_os = "macos") {
            return Self::default();
        }
        let mut limits = Self::base(mode);
        if let Some(relative) = current_group() {
            limits.hierarchy(Path::new(CGROUP_ROOT), &relative, mode, watch);
        }
        limits
    }

    pub(super) fn worker(maximum: bool) -> Self {
        if cfg!(target_os = "macos") {
            return Self::default();
        }
        let mode = if maximum {
            Measure::Ceiling
        } else {
            Measure::Live
        };
        Self::base(mode).for_worker(Path::new(SLICE), mode)
    }

    fn for_worker(mut self, slice: &Path, mode: Measure) -> Self {
        self.hierarchy(slice, Path::new("agent-worker.service"), mode, None);
        self
    }

    // One point-in-time host reading. Each branch still walks all of its
    // own controllers and accounts for its own sibling usage.
    pub(super) fn local_and_worker() -> (Self, Self) {
        if cfg!(target_os = "macos") {
            return (Self::default(), Self::default());
        }
        Self::base(Measure::Live).branches(
            Path::new(CGROUP_ROOT),
            current_group().as_deref(),
            Path::new(SLICE),
        )
    }

    fn branches(self, mount: &Path, relative: Option<&Path>, slice: &Path) -> (Self, Self) {
        let mut local = self;
        if let Some(path) = relative {
            local.hierarchy(mount, path, Measure::Live, None);
        }
        (local, self.for_worker(slice, Measure::Live))
    }
}

pub(crate) fn build_cap() -> usize {
    let cpus = super::budget::affinity();
    let configured = std::env::var("CARGO_BUILD_JOBS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(cpus);
    configured.min(cpus).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_host_sample_keeps_queued_and_local_limits_independent() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        for (name, cpu, tasks, pressure) in [
            ("console", "25000 100000", 21, "0.5"),
            ("agent-worker.service", "150000 100000", 80, "8.0"),
        ] {
            let path = base.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("cpu.max"), cpu).unwrap();
            fs::write(path.join("pids.max"), format!("{tasks}\n")).unwrap();
            fs::write(path.join("pids.current"), "4\n").unwrap();
            fs::write(
                path.join("memory.pressure"),
                format!("full avg10={pressure} total=152\n"),
            )
            .unwrap();
        }
        let shared = Limits {
            memory_pressure: 1.,
            io_pressure: 3.,
            ..Limits::default()
        };
        let sample = || shared.branches(base, Some(Path::new("console")), base);
        let (local, worker) = sample();
        assert_eq!(
            (local.millicores, local.tasks, local.memory_pressure),
            (Some(250), Some(17), 1.)
        );
        assert_eq!(
            (worker.millicores, worker.tasks, worker.memory_pressure),
            (Some(1500), Some(76), 8.)
        );
        assert_eq!((local.io_pressure, worker.io_pressure), (3., 3.));
        fs::write(base.join("console/pids.current"), "9\n").unwrap();
        assert_eq!(sample().0.tasks, Some(12));
        let (host, queue) = shared.branches(base, None, base);
        assert!(host.millicores.is_none() && host.tasks.is_none());
        assert_eq!(queue.tasks, Some(76));
    }

    #[test]
    fn pool_uses_any_wait_total_with_the_same_full_pressure_average() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("io.pressure");
        let sample = |mode, partial: &str| {
            fs::write(&file, format!("{partial}\nfull avg10=6.2 total=120\n")).unwrap();
            let mut observed = Limits::default();
            observed.observe_io(0, &file, mode);
            assert_eq!(observed.io_pressure, 6.2);
            observed.io_stalls
        };
        let row = "some avg10=7.1 total=800";
        let live = sample(Measure::Live, row);
        let pool = sample(Measure::Pool, row);
        assert_eq!(pool.growth(live), Some(680));
        let unknown = sample(Measure::Pool, "some avg10=7.1");
        assert_eq!(unknown.growth(live), None);
        let invalid = sample(Measure::Pool, "some avg10=7.1 total=110");
        assert_eq!(invalid.growth(invalid), None);
        let mut incomplete = Limits {
            io_stalls: pool,
            ..Limits::default()
        };
        incomplete.observe_io(1, &d.path().join("missing"), Measure::Pool);
        assert_eq!(incomplete.io_stalls.growth(pool), None);
    }

    #[test]
    fn intersect_parent_and_leaf_quotas_without_trusting_path_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let leaf = base.join("team/step");
        fs::create_dir_all(&leaf).unwrap();
        for (dir, cpu, max, used, tasks, active) in [
            (base, "max 100000", 600, 200, 40, 38),
            (&base.join("team"), "90000 100000", 500, 410, 40, 32),
            (&leaf, "300000 100000", 300, 40, 10, 3),
        ] {
            for (file, value) in [
                ("cpu.max", cpu.to_owned()),
                ("memory.max", max.to_string()),
                ("memory.current", used.to_string()),
                ("pids.max", tasks.to_string()),
                ("pids.current", active.to_string()),
            ] {
                fs::write(dir.join(file), value).unwrap();
            }
        }
        fs::write(
            leaf.join("io.pressure"),
            "some avg10=9.0\nfull avg10=6.2 avg60=4.2",
        )
        .unwrap();
        let mut observed = Limits::default();
        observed.hierarchy(base, Path::new("../team/step"), Measure::Live, None);
        assert!(observed.memory.is_none());
        observed.hierarchy(base, Path::new("team/step"), Measure::Live, None);
        assert_eq!(
            (observed.millicores, observed.memory, observed.tasks),
            (Some(900), Some(90), Some(2))
        );
        assert_eq!(observed.io_pressure, 6.2);
        assert!(quota("2 0").is_none());
        fs::write(base.join("team/memory.high"), "250").unwrap();
        let mut maximum = Limits::default();
        maximum.hierarchy(base, Path::new("team/step"), Measure::Ceiling, None);
        assert_eq!(
            (maximum.millicores, maximum.memory, maximum.tasks),
            (Some(900), Some(250), Some(10))
        );
    }
    #[test]
    fn fast_subcore_periods_cannot_hide_a_slower_enclosing_quota() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let leaf = base.join("worker");
        fs::create_dir(&leaf).unwrap();
        let read = || {
            let mut limits = Limits::default();
            limits.hierarchy(base, Path::new("worker"), Measure::Live, None);
            (limits.millicores, limits.subcore_gap_us)
        };
        fs::write(leaf.join("cpu.max"), "2500 10000").unwrap();
        for parent in ["max 100000", "200000 100000", "1 0"] {
            fs::write(base.join("cpu.max"), parent).unwrap();
            assert_eq!(read(), (Some(250), Some(7_500)));
        }
        // A long period with almost a full core leaves a smaller gap.
        fs::write(base.join("cpu.max"), "99000 100000").unwrap();
        assert_eq!(read(), (Some(250), Some(7500)));
        fs::write(base.join("cpu.max"), "50000 100000").unwrap();
        assert_eq!(read(), (Some(250), Some(50_000)));
        fs::write(leaf.join("cpu.max"), "max 100000").unwrap();
        assert_eq!(read(), (Some(500), Some(50_000)));
    }

    #[test]
    fn reserve_dirty_shared_and_mapped_data_but_reuse_clean_cache() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::write(p.join("memory.high"), "1500\n").unwrap();
        fs::write(p.join("memory.max"), "2000\n").unwrap();
        fs::write(p.join("memory.current"), "1600\n").unwrap();
        fs::write(
            p.join("memory.stat"),
            "anon 400\nfile 1200\nshmem 120\nfile_dirty 100\nfile_writeback 20\nfile_mapped 60\n",
        )
        .unwrap();
        assert_eq!(headroom(p).map(|h| h.0), Some(800));
        fs::write(p.join("memory.high"), "max\n").unwrap();
        assert_eq!(headroom(p).map(|h| h.0), Some(1300));
        fs::remove_file(p.join("memory.stat")).unwrap();
        assert_eq!(headroom(p).map(|h| h.0), Some(400));
        fs::write(p.join("memory.current"), "2200\n").unwrap();
        assert_eq!(headroom(p).map(|h| h.0), Some(0));
    }
}
