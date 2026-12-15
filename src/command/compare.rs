//! Compare binary stdout to the pinned reference, independently of the log
//! limit. Stderr still goes to the ordinary live log. Never publish payloads.
use super::{bytes, records};
use serde::Serialize;
use std::{fs::File, io, os::unix::fs::FileExt, sync::Arc};
use tokio::io::AsyncReadExt;

pub(crate) enum Expected {
    Bytes { file: Arc<File>, bytes: u64 },
    Records(Arc<records::Index>),
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    pub(super) expected_bytes: u64,
    pub(super) actual_bytes: u64,
    pub first_difference: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) records: Option<records::Summary>,
}

impl Expected {
    pub fn new(file: Arc<File>, bytes: u64) -> Self {
        Self::Bytes { file, bytes }
    }

    pub(super) async fn check(
        self,
        mut pipe: tokio::process::ChildStdout,
    ) -> io::Result<Comparison> {
        // On sustained Linux streams, amortize reader wakeups with a
        // larger pipe. Unprivileged limits may deny resizing. Read and
        // compare exactly the same bytes with the original pipe then.
        let bytes = match &self {
            Self::Bytes { bytes, .. } => *bytes,
            Self::Records(index) => index.len(),
        };
        let mut block = 128 << 10;
        if cfg!(target_os = "linux") && bytes >= 4 << 20 {
            block = 256 << 10;
            #[cfg(target_os = "linux")]
            super::pipe::enlarge(&pipe, block);
        }
        let file = match self {
            Self::Bytes { file, .. } => file,
            Self::Records(index) => return index.check(pipe).await,
        };
        // Bound each side independently of the fixture and the command.
        // Overlap potentially blocking workspace I/O with incoming stdout.
        let chunk = bytes.min(block as u64) as usize;
        let mut actual = vec![0; chunk];
        let mut reference = vec![0; chunk];
        let mut received = 0;
        let mut first = None;
        while received < bytes {
            let count = (bytes - received).min(chunk as u64) as usize;
            let source = file.clone();
            let read = tokio::task::spawn_blocking(move || -> io::Result<_> {
                source.read_exact_at(&mut reference[..count], received)?;
                Ok(reference)
            });
            let mut used = 0;
            while used < count {
                let n = pipe.read(&mut actual[used..count]).await?;
                if n == 0 {
                    break;
                }
                used += n;
            }
            reference = read.await.map_err(io::Error::other)??;
            let difference = bytes::difference(&reference[..count], &actual[..used]);
            first = difference.map(|i| received + i as u64 + 1);
            received += used as u64;
            if first.is_some() {
                break;
            }
        }
        // Drain even after a mismatch. Closing the pipe early could change a
        // program's exit status or prevent it from running its cleanup.
        let extra = tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
        if extra != 0 && first.is_none() {
            first = Some(received + 1);
        }
        Ok(Comparison {
            expected_bytes: bytes,
            actual_bytes: received.saturating_add(extra),
            first_difference: first,
            records: None,
        })
    }
}
