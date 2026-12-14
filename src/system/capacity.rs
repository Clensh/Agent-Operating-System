//! Estimate room for a new build at both the service and the enclosing slice.
//! The kernel's limits remain authoritative. Do not count resident file cache
//! twice, or a completed build can prevent the next one from ever starting.
use std::{fs, path::Path};

pub(super) const SLICE: &str = "/sys/fs/cgroup/agentos.slice";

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

fn headroom(path: &Path) -> Option<u64> {
    let read = |key| fs::read_to_string(path.join(key)).ok();
    let ceiling = ["memory.high", "memory.max"]
        .iter()
        .filter_map(|&key| read(key)?.trim().parse::<u64>().ok())
        .min()?;
    let used = read("memory.current").and_then(|v| v.trim().parse::<u64>().ok())?;
    let cached = read("memory.stat").map_or(0, |stat| clean_cache(&stat));
    Some(ceiling.saturating_sub(used.saturating_sub(cached)))
}

pub(super) fn available() -> Option<u64> {
    let parent = Path::new(SLICE);
    let worker = parent.join("agent-worker.service");
    [parent, worker.as_path()]
        .into_iter()
        .filter_map(headroom)
        .min()
}

pub(crate) fn build_cap() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, |v| v.get());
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
        assert_eq!(headroom(p), Some(800));
        fs::write(p.join("memory.high"), "max\n").unwrap();
        assert_eq!(headroom(p), Some(1300));
        fs::remove_file(p.join("memory.stat")).unwrap();
        assert_eq!(headroom(p), Some(400));
        fs::write(p.join("memory.current"), "2200\n").unwrap();
        assert_eq!(headroom(p), Some(0));
    }
}
