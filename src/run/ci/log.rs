//! One rolling window per exclusive CI run. A command never waits for a
//! browser, a database write or a network client while draining its pipes.
use crate::command::LOG_WINDOW as LIMIT;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::VecDeque};

pub(super) const FILE: &str = "pipeline-log.json";

#[derive(Default)]
pub(super) struct Log(RefCell<Buffer>);

#[derive(Default)]
struct Buffer {
    data: VecDeque<u8>,
    last_step: String,
    revision: u64,
    dirty: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Tail {
    pub id: String,
    revision: u64,
    text: String,
}

impl Log {
    pub fn append(&self, name: &str, chunk: &[u8]) {
        let mut buf = self.0.borrow_mut();
        if buf.last_step != name {
            buf.last_step.clear();
            buf.last_step.push_str(name);
            buf.extend(b"\n[");
            buf.extend(name.as_bytes());
            buf.extend(b"] ");
        }
        buf.extend(chunk);
        buf.dirty = true;
    }

    pub fn flush(&self, id: &str, save: impl FnOnce(&Tail) -> bool) -> u64 {
        let mut buf = self.0.borrow_mut();
        if buf.dirty {
            let item = Tail {
                id: id.into(),
                revision: buf.revision + 1,
                text: String::from_utf8_lossy(buf.data.make_contiguous()).into_owned(),
            };
            if save(&item) {
                buf.dirty = false;
                buf.revision = item.revision;
            }
        }
        buf.revision
    }
}

impl Buffer {
    fn extend(&mut self, input: &[u8]) {
        let chunk = &input[input.len().saturating_sub(LIMIT)..];
        let discard = (self.data.len() + chunk.len()).saturating_sub(LIMIT);
        self.data.drain(..discard);
        self.data.extend(chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_streams_coalesce_retry_and_keep_only_the_final_window() {
        let log = Log::default();
        log.append("build", &vec![b'a'; LIMIT * 3]);
        log.append("build", b"built");
        log.append("test", b"failed");
        assert_eq!(log.flush("a", |_| false), 0);
        let rev = log.flush("a", |data| {
            assert_eq!(data.text.len(), LIMIT);
            assert!(data.text.ends_with("built\n[test] failed"));
            true
        });
        assert_eq!(rev, 1);
        assert_eq!(log.flush("a", |_| panic!("no new data")), 1);
        log.append("test", &[0xff, b'\n']);
        assert_eq!(log.flush("a", |data| data.text.ends_with("failed�\n")), 2);
    }
}
