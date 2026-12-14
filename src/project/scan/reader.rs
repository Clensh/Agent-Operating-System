//! Concurrent reads, ordered consumption. Start with a short synchronous
//! prefix so matches near the start never launch threads. After that each
//! extra reader can have at most one bounded block in flight.
use crate::{project::files, system::Budget};
use anyhow::Result;
use std::{fs::File, sync::mpsc::sync_channel, thread};

const PREFIX: usize = 64;
const BLOCK: usize = 32;
const MAX_BUFFER: usize = 256 * 1024;

struct Block {
    data: Vec<u8>,
    end: Vec<(usize, bool)>,
}

impl Block {
    fn load(root: &File, paths: &[String], scratch: &mut Vec<u8>) -> Self {
        let mut block = Self {
            data: Vec::with_capacity(4096),
            end: Vec::with_capacity(BLOCK),
        };
        for path in paths {
            let ok = files::read_into(root, path, scratch).is_ok();
            block.data.extend_from_slice(scratch);
            block.end.push((block.data.len(), ok));
            if block.data.len() >= MAX_BUFFER {
                break;
            }
        }
        block
    }

    fn get(&self, n: usize) -> Option<(&[u8], bool)> {
        let &(stop, ok) = self.end.get(n)?;
        let start = if n == 0 { 0 } else { self.end[n - 1].0 };
        Some((&self.data[start..stop], ok))
    }
}

pub(super) fn walk(
    root: &File,
    paths: &[String],
    mut visit: impl FnMut(usize, Option<&str>, usize) -> Result<bool>,
) -> Result<()> {
    let mut scratch = vec![];
    let mut consume = |i: usize, prefetched: Option<(&[u8], bool)>| {
        let (bytes, ok) = match prefetched {
            Some(data) => data,
            None => {
                let ok = files::read_into(root, &paths[i], &mut scratch).is_ok();
                (&scratch[..], ok)
            }
        };
        let text = if ok {
            std::str::from_utf8(bytes).ok()
        } else {
            None
        };
        visit(i, text, bytes.len())
    };
    let prefix = if paths.len() < 2048 {
        paths.len()
    } else {
        PREFIX
    };
    for i in 0..prefix {
        if !consume(i, None)? {
            return Ok(());
        }
    }
    let rest = &paths[prefix..];
    if rest.is_empty() {
        return Ok(());
    }
    let lanes = Budget::local().read_parallelism;
    thread::scope(|scope| {
        let mut queues = vec![None];
        for lane in 1..lanes {
            let (send, recv) = sync_channel(0);
            let worker = thread::Builder::new().spawn_scoped(scope, move || {
                let mut buf = Vec::new();
                for chunk in rest.chunks(BLOCK).skip(lane).step_by(lanes) {
                    if send.send(Block::load(root, chunk, &mut buf)).is_err() {
                        break;
                    }
                }
            });
            queues.push(worker.is_ok().then_some(recv));
        }
        for (number, chunk) in rest.chunks(BLOCK).enumerate() {
            let block = queues[number % lanes].as_ref().and_then(|q| q.recv().ok());
            for offset in 0..chunk.len() {
                let data = block.as_ref().and_then(|b| b.get(offset));
                if !consume(prefix + number * BLOCK + offset, data)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn short_blocks_binary_and_early_stop_stay_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = files::directory(dir.path()).unwrap();
        let data = "x".repeat(MAX_BUFFER + 17);
        for (name, body) in [("short", "ok"), ("huge", data.as_str()), ("binary", "a\0b")] {
            fs::write(dir.path().join(name), body).unwrap();
        }
        let mut paths = vec![String::from("short"); 2300];
        for i in [PREFIX + BLOCK, PREFIX + BLOCK * 3, 2045] {
            paths[i] = "huge".into();
            paths[i + 1] = "binary".into();
            paths[i + 2] = "missing".into();
        }
        for until in [43, 67, 100, 2300] {
            let mut next = 0;
            walk(&root, &paths, |i, body, n| {
                assert_eq!(i, next);
                next += 1;
                let expected = match paths[i].as_str() {
                    "short" => (Some("ok"), 2),
                    "huge" => (Some(data.as_str()), data.len()),
                    "binary" => (None, 3),
                    _ => (None, 0),
                };
                assert_eq!((body, n), expected);
                Ok(next < until)
            })
            .unwrap();
            assert_eq!(next, until);
        }
    }
}
