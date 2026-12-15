//! Optional Linux throughput hints for long command streams. Only the
//! original child is observed. A missing counter never fails a command.
use std::{
    os::fd::AsFd,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

// The two readers and the wait future are polled by the same task. The
// atomic permits moving that task across threads without a lock.
pub(super) struct Producer(AtomicU32);

impl Producer {
    pub fn new(id: u32) -> Self {
        Self(AtomicU32::new(id))
    }

    pub fn finished(&self) {
        self.0.store(0, Relaxed);
    }

    #[cfg(target_os = "linux")]
    pub fn bulk(&self, pipe: &impl AsFd) -> bool {
        let id = self.0.load(Relaxed);
        if id == 0
            || !std::fs::read_to_string(format!("/proc/{id}/io")).is_ok_and(|s| bulk_writes(&s))
        {
            return false;
        }
        enlarge(pipe, 256 << 10);
        true
    }

    #[cfg(not(target_os = "linux"))]
    pub fn bulk(&self, _: &impl AsFd) -> bool {
        false
    }
}

// These are totals across file descriptors, including waited-for children.
// Use them only for buffer sizing. Backlog alone also picks up small writes,
// where a larger ring can increase contention between the reader and writer.
#[cfg(any(target_os = "linux", test))]
fn bulk_writes(stats: &str) -> bool {
    let count = |key: &str| {
        stats
            .lines()
            .find_map(|s| s.strip_prefix(key)?.trim().parse::<u64>().ok())
    };
    let (Some(bytes), Some(writes)) = (count("wchar:"), count("syscw:")) else {
        return false;
    };
    bytes >= 128 << 10 && writes > 0 && bytes / writes >= 16 << 10
}

#[cfg(target_os = "linux")]
pub(super) fn enlarge(pipe: &impl AsFd, capacity: usize) {
    use rustix::pipe::{fcntl_getpipe_size, fcntl_setpipe_size};
    // Respect a larger inherited buffer and tolerate kernel or container caps.
    if fcntl_getpipe_size(pipe).is_ok_and(|n| n < capacity) {
        let _ = fcntl_setpipe_size(pipe, capacity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_observed_bulk_writes_justify_larger_pipes() {
        let data = "rchar: 221\nwchar: 524288\nsyscr: 9\nsyscw: 32\nwrite_bytes: 0\n";
        assert!(bulk_writes(data));
        // Small logger, short output, zero calls and missing counters.
        assert!(!bulk_writes(&data.replace("syscw: 32", "syscw: 128")));
        assert!(!bulk_writes("wchar: 65536\nsyscw: 1\n"));
        assert!(!bulk_writes("wchar: 524288\nsyscw: 0\n"));
        assert!(!bulk_writes("wchar: 524288\n"));
        assert!(!bulk_writes("wchar: n/a\nsyscw: 1\n"));
    }
}
