//! Optional Linux CPU placement for independent single-threaded groups.
//! Admission stays with the scheduler. No group waits for a preferred CPU.
use std::cell::{OnceCell, RefCell};
use tokio::process::Command;

#[derive(Default)]
pub(super) struct Pool(OnceCell<RefCell<Vec<usize>>>);

fn available() -> Vec<usize> {
    #[cfg(target_os = "linux")]
    if let Ok(mask) = rustix::thread::sched_getaffinity(None)
        && mask.count() > 1
    {
        let mut ids: Vec<_> = (0..rustix::thread::CpuSet::MAX_CPU)
            .filter(|&cpu| mask.is_set(cpu))
            .collect();
        // Independent CLI runs should not all start on the same processor.
        let offset = std::process::id() as usize % ids.len();
        ids.rotate_left(offset);
        return ids;
    }
    Vec::new()
}

impl Pool {
    pub fn take(&self) -> Option<Hint<'_>> {
        let free = self.0.get_or_init(|| RefCell::new(available()));
        let cpu = free.borrow_mut().pop()?;
        Some(Hint { free, cpu })
    }
}

/// One lease spans all commands in the group. Cancellation and early
/// returns release the same slot as a successful exit.
pub(super) struct Hint<'a> {
    free: &'a RefCell<Vec<usize>>,
    cpu: usize,
}

impl Drop for Hint<'_> {
    fn drop(&mut self) {
        self.free.borrow_mut().push(self.cpu);
    }
}

impl Hint<'_> {
    #[cfg(target_os = "linux")]
    pub fn apply(&self, cmd: &mut Command) {
        use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};
        let id = self.cpu;
        let mut one = CpuSet::new();
        one.set(id);
        // SAFETY: Only fixed-size stack values and Linux affinity syscalls
        // after fork. The index is in range by construction. No allocation,
        // locking or logging. Check the actual child mask before narrowing
        // it, and keep the inherited placement if the kernel refuses.
        unsafe {
            cmd.pre_exec(move || {
                if let Ok(mask) = sched_getaffinity(None)
                    && mask.is_set(id)
                {
                    let _ = sched_setaffinity(None, &one);
                }
                Ok(())
            });
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn apply(&self, _cmd: &mut Command) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_groups_share_sparse_masks_and_return_slots_on_drop() {
        let pool = Pool(OnceCell::from(RefCell::new(vec![19, 3])));
        let first = pool.take().unwrap();
        let other = pool.take().unwrap();
        assert_eq!((first.cpu, other.cpu), (3, 19));
        assert!(pool.take().is_none());
        drop(first);
        let next = pool.take().unwrap();
        assert_eq!(next.cpu, 3);
        assert!(pool.take().is_none());
        drop(other);
        assert_eq!(pool.take().unwrap().cpu, 19);
    }
}
