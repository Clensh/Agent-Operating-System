//! Prepare bounded blocks in parallel and consume them in input order.
//! The calling thread owns lane zero and any lane that could not start.
//! A rendezvous channel limits each helper to one outstanding block.
use anyhow::{Context, Result};
use std::{sync::mpsc::sync_channel, thread};

thread_local! {
    static READERS: std::cell::Cell<usize> = const {std::cell::Cell::new(usize::MAX)};
}

// A synchronous batch can reserve one slot for unrelated lookups while
// scanning. Only reduce the live local limit. Never cache host telemetry.
pub(crate) fn with_read_limit<T>(limit: usize, work: impl FnOnce() -> T) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            READERS.set(self.0);
        }
    }
    let old = Restore(READERS.get());
    READERS.set(old.0.min(limit.max(1)));
    work()
}

pub(super) fn lanes(commands: bool) -> usize {
    let limit = READERS.get();
    if limit == 1 {
        return 1;
    }
    let current = crate::system::Budget::local();
    let readers = limit.min(current.read_parallelism);
    if commands {
        readers.min(current.command_parallelism)
    } else {
        readers
    }
}

pub(super) fn chunks<T: Sync, R: Send>(
    input: &[T],
    block: usize,
    lanes: usize,
    load: impl Fn(&[T], &mut Vec<u8>) -> R + Sync,
    mut visit: impl FnMut(usize, &[T], Option<R>) -> Result<bool>,
) -> Result<()> {
    let count = lanes.min(input.len().div_ceil(block)).max(1);
    if count == 1 {
        for (i, slice) in input.chunks(block).enumerate() {
            if !visit(i * block, slice, None)? {
                break;
            }
        }
        return Ok(());
    }
    thread::scope(|scope| {
        let mut queues = vec![None];
        let mut workers = Vec::with_capacity(count - 1);
        for lane in 1..count {
            let (send, recv) = sync_channel(0);
            let load = &load;
            let worker = thread::Builder::new().spawn_scoped(scope, move || {
                let mut scratch = Vec::new();
                for slice in input.chunks(block).skip(lane).step_by(count) {
                    if send.send(load(slice, &mut scratch)).is_err() {
                        break;
                    }
                }
            });
            queues.push(worker.is_ok().then_some(recv));
            workers.extend(worker);
        }
        let result = (|| {
            for (i, slice) in input.chunks(block).enumerate() {
                let ready = queues[i % count]
                    .as_ref()
                    .map(|q| q.recv())
                    .transpose()
                    .context("project reader interrupted")?;
                if !visit(i * block, slice, ready)? {
                    break;
                }
            }
            Ok(())
        })();
        // Release blocked senders even on a failed or short visit. Join
        // every helper before returning an error to the calling tool.
        drop(queues);
        let mut failed = false;
        for worker in workers {
            failed |= worker.join().is_err();
        }
        anyhow::ensure!(!failed, "project reader failed");
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[test]
    fn nested_readers_can_only_lower_the_limit_and_the_caller_recovers() {
        let old = READERS.get();
        with_read_limit(2, || {
            with_read_limit(1, || {
                with_read_limit(4, || assert_eq!(lanes(true), 1));
                assert_eq!(lanes(false), 1);
            });
            assert_eq!(READERS.get(), 2);
        });
        assert_eq!(READERS.get(), old);
    }

    #[test]
    fn early_stop_consumes_only_an_ordered_prefix_and_releases_workers() {
        let data: Vec<_> = (0..999).collect();
        for lanes in 1..=4 {
            let reads = AtomicUsize::new(0);
            let mut observed = vec![];
            chunks(
                &data,
                8,
                lanes,
                |slice, _| {
                    reads.fetch_add(1, Relaxed);
                    slice.to_vec()
                },
                |start, slice, loaded| {
                    if let Some(copy) = loaded {
                        assert_eq!(slice, copy);
                    }
                    assert_eq!(observed.len(), start);
                    observed.extend_from_slice(slice);
                    Ok(start < 64)
                },
            )
            .unwrap();
            assert_eq!(observed.len(), 72);
            assert_eq!(observed, data[..72]);
            // At most one speculative block per reader.
            assert!(reads.load(Relaxed) < 9 - 9_usize.div_ceil(lanes) + lanes);
        }
    }

    #[test]
    fn failed_visit_is_propagated_even_with_pending_reads() {
        let values = [5u8; 144];
        let failure = chunks(
            &values,
            6,
            3,
            |chunk, _| chunk.len(),
            |i, _, _| {
                anyhow::ensure!(i < 12, "stop");
                Ok(true)
            },
        )
        .unwrap_err();
        assert_eq!(failure.to_string(), "stop");
    }
}
