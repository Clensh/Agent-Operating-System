//! When a queued job cannot start, nothing normally wakes the worker
//! after a sibling exits. A drop in a cheap kernel counter can prompt a
//! full admission check. The counter alone never authorizes a claim.
use super::{CGROUP_ROOT, MIB, ceiling, current_group, number};
use crate::system::{
    Metrics,
    metrics::{BUILD_MEMORY, MIN_TASKS},
};
use std::{fs::File, os::unix::fs::FileExt, path::Path, time::Duration};
use tokio::time::{self, Instant};

struct Probe {
    file: File,
    threshold: u64,
}

impl Probe {
    fn read(file: &File) -> Option<u64> {
        let mut buf = [0; 32];
        let n = file.read_at(&mut buf, 0).ok()?;
        std::str::from_utf8(&buf[..n])
            .ok()?
            .strip_suffix('\n')?
            .parse()
            .ok()
    }

    fn open(path: &Path, delta: u64) -> Option<Self> {
        let file = File::open(path).ok()?;
        let threshold = Self::read(&file)?.checked_sub(delta)?;
        Some(Self { file, threshold })
    }
}

#[derive(Default)]
struct Release(Vec<Probe>);

impl Release {
    fn watch(base: &Path, relative: &Path, memory: bool, tasks: bool) -> Self {
        let mut probes = Vec::new();
        for group in relative
            .ancestors()
            .take(8)
            .take_while(|p| !p.as_os_str().is_empty())
        {
            let path = base.join(group);
            if memory && ceiling(&path).is_some() {
                probes.extend(Probe::open(&path.join("memory.current"), 4 * MIB));
            }
            if tasks && number(&path, "pids.max").is_some() {
                probes.extend(Probe::open(&path.join("pids.current"), 1));
            }
        }
        Self(probes)
    }

    fn changed(&self) -> bool {
        self.0
            .iter()
            .any(|p| Probe::read(&p.file).is_some_and(|v| v <= p.threshold))
    }
}

pub(crate) async fn recheck(held: Option<&Metrics>, holds: u8) {
    let Some(m) = held else {
        // Lost datagram fallback. An idle worker opens no extra files.
        return time::sleep(Duration::from_secs(8)).await;
    };
    let delay = match holds {
        0 | 1 => 125,
        2 => 250,
        3 => 500,
        _ => 1000,
    };
    let until = Instant::now() + Duration::from_millis(delay);
    let graph = m.restriction().is_none();
    let memory = m.build_memory.is_some_and(|n| graph || n < BUILD_MEMORY);
    let tasks = m.build_tasks.is_some_and(|n| graph || n < MIN_TASKS);
    // Bound the extra reads even when the queue cannot make progress.
    if holds <= 33
        && (memory || tasks)
        && let Some(group) = current_group()
    {
        let release = Release::watch(Path::new(CGROUP_ROOT), &group, memory, tasks);
        let tick = Duration::from_millis(match holds {
            0..=4 => 16,
            5..=7 => 32,
            8..=15 => 80,
            _ => 160,
        });
        while !release.0.is_empty() && Instant::now() + tick < until {
            time::sleep(tick).await;
            if release.changed() {
                return;
            }
        }
    }
    time::sleep_until(until).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_a_real_drop_in_a_watched_controller_prompts_an_early_retry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let leaf = root.join("team/worker");
        fs::create_dir_all(&leaf).unwrap();
        fs::write(root.join("team/memory.high"), format!("{}\n", 40 * MIB)).unwrap();
        fs::write(leaf.join("pids.max"), "50\n").unwrap();
        // An unconstrained outer slice can be noisy without limiting us.
        let noise = leaf.join("memory.current");
        fs::write(&noise, format!("{}\n", 26 * MIB)).unwrap();
        let memory = root.join("team/memory.current");
        let pids = leaf.join("pids.current");
        fs::write(&memory, format!("{}\n", 30 * MIB)).unwrap();
        fs::write(&pids, "41\n").unwrap();
        let observed = |mem, pid| Release::watch(root, Path::new("team/worker"), mem, pid);
        let room = observed(true, false);
        let tasks = observed(false, true);
        let both = observed(true, true);
        assert!(observed(false, false).0.is_empty());
        fs::write(&noise, "0\n").unwrap();
        assert!(!both.changed());
        fs::write(&memory, format!("{}\n", 29 * MIB)).unwrap();
        fs::write(&pids, "42\n").unwrap();
        assert!(!both.changed());
        fs::write(&memory, "2").unwrap();
        fs::write(&pids, "max\n").unwrap();
        assert!(!both.changed());
        fs::write(&memory, format!("{}\n", 20 * MIB)).unwrap();
        assert!(room.changed() && both.changed() && !tasks.changed());
        fs::write(&memory, format!("{}\n", 50 * MIB)).unwrap();
        fs::write(&pids, "40\n").unwrap();
        assert!(tasks.changed() && both.changed() && !room.changed());
    }
}
