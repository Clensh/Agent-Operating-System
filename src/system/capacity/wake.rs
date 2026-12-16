//! A blocked queue receives no message when a sibling exits. Watch the
//! limiting counters until the next regular sample. A change can only
//! prompt a full admission check, never authorize a job.
use super::MIB;
use crate::system::{
    Metrics,
    metrics::{BUILD_MEMORY, MIN_TASKS},
};
use std::{
    fs::File,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{self, Instant};

// Capture usage at the admission read itself. A release can fall in the
// gap between that read and the decision to arm a watch.
#[derive(Default)]
pub(crate) struct Sample {
    memory: Option<(PathBuf, u64)>,
    tasks: Option<(PathBuf, u64)>,
}

impl Sample {
    pub(super) fn memory(&mut self, group: &Path, used: u64) {
        self.memory = Some((group.join("memory.current"), used));
    }

    pub(super) fn tasks(&mut self, group: &Path, used: u64) {
        self.tasks = Some((group.join("pids.current"), used));
    }

    pub(crate) fn into_hold(mut self, m: &Metrics) -> Self {
        // A specific graph can need more than the ordinary build limits.
        if m.restriction().is_some() {
            if m.build_memory.is_none_or(|n| n >= BUILD_MEMORY) {
                self.memory = None;
            }
            if m.build_tasks.is_none_or(|n| n >= MIN_TASKS) {
                self.tasks = None;
            }
        }
        self
    }

    fn probes(self) -> [Option<Probe>; 2] {
        [
            Probe::open(self.memory, 4 * MIB),
            Probe::open(self.tasks, 1),
        ]
    }
}

struct Probe {
    file: File,
    threshold: u64,
}

impl Probe {
    fn open(sample: Option<(PathBuf, u64)>, delta: u64) -> Option<Self> {
        let (file, used) = sample?;
        let threshold = used.checked_sub(delta)?;
        Some(Self {
            file: File::open(file).ok()?,
            threshold,
        })
    }

    fn read(&self) -> Option<u64> {
        let mut buf = [0; 32];
        let n = self.file.read_at(&mut buf, 0).ok()?;
        std::str::from_utf8(&buf[..n])
            .ok()?
            .strip_suffix('\n')?
            .parse()
            .ok()
    }

    fn changed(&self) -> bool {
        self.read().is_some_and(|v| v <= self.threshold)
    }
}

pub(crate) async fn recheck(held: Option<Sample>, holds: u8) {
    let Some(sample) = held else {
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
    if holds <= 33 {
        let probes = sample.probes();
        let tick = Duration::from_millis(match holds {
            0..=4 => 16,
            5..=7 => 32,
            8..=15 => 80,
            _ => 160,
        });
        while probes.iter().any(Option::is_some) && Instant::now() + tick < until {
            time::sleep(tick).await;
            if probes.iter().flatten().any(Probe::changed) {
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
    fn release_between_sampling_and_arming_is_observed() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let group = Path::new("worker");
        let leaf = base.join(group);
        fs::create_dir(&leaf).unwrap();
        fs::write(leaf.join("pids.max"), "24\n").unwrap();
        fs::write(leaf.join("pids.current"), "20\n").unwrap();
        fs::write(base.join("memory.high"), format!("{}\n", 40 * MIB)).unwrap();
        fs::write(base.join("memory.current"), format!("{}\n", 30 * MIB)).unwrap();
        let mut sample = Sample::default();
        let mut limits = super::super::Limits::default();
        limits.hierarchy(base, group, super::super::Measure::Live, Some(&mut sample));
        assert_eq!((limits.tasks, limits.memory), (Some(4), Some(10 * MIB)));
        fs::write(leaf.join("pids.current"), "4\n").unwrap();
        fs::write(base.join("memory.current"), format!("{}\n", 10 * MIB)).unwrap();
        assert_eq!(
            sample
                .probes()
                .into_iter()
                .flatten()
                .filter(Probe::changed)
                .count(),
            2
        );
    }

    #[test]
    fn only_a_real_drop_in_a_limiting_controller_prompts_an_early_retry() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let group = Path::new("team/worker");
        let leaf = base.join(group);
        fs::create_dir_all(&leaf).unwrap();
        fs::write(base.join("team/memory.high"), format!("{}\n", 40 * MIB)).unwrap();
        fs::write(leaf.join("pids.max"), "50\n").unwrap();
        let noise = leaf.join("memory.current");
        fs::write(leaf.join("memory.max"), format!("{}\n", 100 * MIB)).unwrap();
        fs::write(&noise, format!("{}\n", 26 * MIB)).unwrap();
        let memory = base.join("team/memory.current");
        let pids = leaf.join("pids.current");
        fs::write(&memory, format!("{}\n", 30 * MIB)).unwrap();
        fs::write(&pids, "41\n").unwrap();
        let mut sample = Sample::default();
        super::super::Limits::default().hierarchy(
            base,
            group,
            super::super::Measure::Live,
            Some(&mut sample),
        );
        let probes = sample.probes();
        let changes = || probes.iter().flatten().filter(|p| p.changed()).count();
        assert!(probes.iter().all(Option::is_some));
        fs::write(noise, "0\n").unwrap();
        fs::write(&memory, format!("{}\n", 29 * MIB)).unwrap();
        fs::write(&pids, "42\n").unwrap();
        assert_eq!(changes(), 0);
        fs::write(&memory, "2").unwrap();
        fs::write(&pids, "max\n").unwrap();
        assert_eq!(changes(), 0);
        fs::write(&memory, format!("{}\n", 23 * MIB)).unwrap();
        assert_eq!(changes(), 1);
        fs::write(&pids, "40\n").unwrap();
        assert_eq!(changes(), 2);
    }
}
