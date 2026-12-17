//! Compare binary stdout to the pinned reference, independently of the log
//! limit. Stderr still goes to the ordinary live log. Never publish payloads.
use super::{assertions::Stream, bytes, document, records};
use serde::Serialize;
use std::{fs::File, io, os::unix::fs::FileExt, sync::Arc, time::Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

// The document parser runs after EOF. Keep it outside the short post-exit
// timeout for abandoned pipes, while enforcing the original case deadline.
pub(super) enum Receipt {
    Ready(Comparison),
    Document(Arc<document::Plan>, Vec<u8>),
    Records(Arc<records::Index>, Vec<u8>, u64),
}

impl Receipt {
    pub(super) async fn finish(self, deadline: Instant) -> io::Result<Option<Comparison>> {
        if let Self::Ready(result) = self {
            return Ok(Some(result));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        // Join even on expiry so another case cannot reuse the reservation.
        tokio::task::spawn_blocking(move || match self {
            Self::Document(plan, data) => Ok(plan.check(&data, deadline)),
            Self::Records(index, data, actual) => index.finish(&data, actual, deadline),
            Self::Ready(_) => unreachable!(),
        })
        .await
        .map_err(io::Error::other)?
    }
}

pub(super) fn reference(file: &File, bytes: u64, deadline: Instant) -> anyhow::Result<Vec<u8>> {
    let size = u32::try_from(bytes)? as usize;
    let mut text = Vec::new();
    text.try_reserve_exact(size)?;
    text.resize(size, 0);
    for (i, buf) in text.chunks_mut(1 << 20).enumerate() {
        anyhow::ensure!(Instant::now() < deadline, "reference read timed out");
        file.read_exact_at(buf, (i as u64) << 20)?;
    }
    Ok(text)
}

#[derive(Clone)]
pub(crate) enum Expected {
    Bytes { file: Arc<File>, bytes: u64 },
    Records(Arc<records::Index>),
    Document(Arc<document::Plan>),
    Checks(Box<Stream>),
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    pub(super) expected_bytes: u64,
    pub(super) actual_bytes: u64,
    pub first_difference: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) records: Option<records::Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) byte_checks: Option<ByteChecks>,
}

#[derive(Serialize)]
pub(super) struct ByteChecks {
    pub count: usize,
    pub first_failure: Option<usize>,
}

impl Comparison {
    pub(super) fn failure(&self) -> Option<String> {
        if let Some(checks) = &self.byte_checks {
            if let Some(byte) = self.first_difference {
                return Some(format!("stdout length differs at byte {byte}"));
            }
            return checks
                .first_failure
                .map(|i| format!("stdout byte check {i} failed"));
        }
        self.first_difference
            .map(|n| format!("stdout differs from fixture at byte {n}"))
    }
}

impl Expected {
    pub fn new(file: Arc<File>, bytes: u64) -> Self {
        Self::Bytes { file, bytes }
    }

    pub(super) async fn check(self, pipe: tokio::process::ChildStdout) -> io::Result<Receipt> {
        match self {
            Self::Bytes { file, bytes } => {
                // A short burst can fit in one ring, while a longer export
                // can keep producing during the next comparison.
                #[cfg(target_os = "linux")]
                if bytes > 64 << 10 {
                    super::pipe::enlarge(&pipe, bytes.min(512 << 10) as usize);
                }
                exact(file, bytes, pipe).await.map(Receipt::Ready)
            }
            Self::Records(index) => {
                #[cfg(target_os = "linux")]
                if index.len() >= 512 << 10 {
                    super::pipe::enlarge(&pipe, 256 << 10);
                }
                index.collect(pipe).await
            }
            Self::Document(plan) => plan.collect(pipe).await,
            Self::Checks(stream) => stream.check(pipe).await.map(Receipt::Ready),
        }
    }
}

// Try a complete read without waiting on filesystem I/O. Any short
// read or unsupported operation disables this hint for the stream.
#[cfg(target_os = "linux")]
fn ready(file: &File, block: &mut [u8], offset: u64) -> bool {
    use rustix::io::{ReadWriteFlags, preadv2};
    let count = block.len();
    let mut dst = [io::IoSliceMut::new(block)];
    preadv2(file, &mut dst, offset, ReadWriteFlags::NOWAIT) == Ok(count)
}

#[cfg(not(target_os = "linux"))]
fn ready(_: &File, _: &mut [u8], _: u64) -> bool {
    false
}

/// Keep at most `limit` bytes. The caller still drains and counts any excess.
pub(super) async fn bounded(
    pipe: &mut (impl AsyncRead + Unpin),
    mut data: Vec<u8>,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let count = limit - data.len();
    data.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut take = pipe.take(count as u64);
    let mut slice = 0;
    while data.len() < limit {
        let n = take.read_buf(&mut data).await?;
        if n == 0 {
            break;
        }
        slice += n;
        if slice >= 1 << 20 {
            tokio::task::yield_now().await;
            slice = 0;
        }
    }
    Ok(data)
}

/// Count rejected or excess bytes using a nonempty buffer already owned by the reader.
pub(super) async fn drain(
    pipe: &mut (impl AsyncRead + Unpin),
    buffer: &mut [u8],
) -> io::Result<u64> {
    let mut bytes = 0u64;
    let mut slice = 0;
    loop {
        let n = pipe.read(buffer).await?;
        if n == 0 {
            return Ok(bytes);
        }
        bytes = bytes.saturating_add(n as u64);
        slice += n;
        if slice >= 1 << 20 {
            tokio::task::yield_now().await;
            slice = 0;
        }
    }
}

pub(super) async fn take(
    pipe: &mut (impl AsyncRead + Unpin),
    block: &mut [u8],
) -> io::Result<usize> {
    let mut used = 0;
    while used < block.len() {
        let n = pipe.read(&mut block[used..]).await?;
        if n == 0 {
            break;
        }
        used += n;
    }
    Ok(used)
}

async fn exact(
    file: Arc<File>,
    bytes: u64,
    mut pipe: impl AsyncRead + Unpin,
) -> io::Result<Comparison> {
    let block = if cfg!(target_os = "linux") {
        256 << 10
    } else {
        128 << 10
    };
    let chunk = bytes.min(block) as usize;
    let mut actual = vec![0; chunk.max(8192)];
    let mut reference = vec![0; chunk];
    let mut received = 0;
    let mut first = None;
    let mut nowait = bytes >= 64 << 10;
    while received < bytes {
        let count = (bytes - received).min(chunk as u64) as usize;
        // A short speculative read must be overwritten in full. Overlap
        // any potentially blocking I/O with the pipe, off the runtime thread.
        nowait = nowait && ready(&file, &mut reference[..count], received);
        let used = if nowait {
            take(&mut pipe, &mut actual[..count]).await?
        } else {
            let source = file.clone();
            let read = tokio::task::spawn_blocking(move || -> io::Result<_> {
                source.read_exact_at(&mut reference[..count], received)?;
                Ok(reference)
            });
            let n = take(&mut pipe, &mut actual[..count]).await?;
            reference = read.await.map_err(io::Error::other)??;
            n
        };
        let difference = bytes::difference(&reference[..count], &actual[..used]);
        first = difference.map(|i| received + i as u64 + 1);
        received += used as u64;
        if first.is_some() {
            break;
        }
        // A ready reference and a full pipe can both complete synchronously.
        if nowait && received < bytes && received.is_multiple_of(1 << 20) {
            tokio::task::yield_now().await;
        }
    }
    // Drain even after a mismatch. Closing the pipe early could change a
    // program's exit status or prevent it from running its cleanup.
    let extra = drain(&mut pipe, &mut actual).await?;
    if extra != 0 && first.is_none() {
        first = Some(received + 1);
    }
    Ok(Comparison {
        expected_bytes: bytes,
        actual_bytes: received.saturating_add(extra),
        first_difference: first,
        records: None,
        byte_checks: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn a_short_reference_cannot_match_bytes_left_over_from_the_previous_block() {
        let mut file = tempfile::tempfile().unwrap();
        let data = vec![0x1d; (512 << 10) + 37];
        file.write_all(&data).unwrap();
        let file = Arc::new(file);
        let n = data.len() as u64;
        let result = exact(file.clone(), n, &data[..]).await.unwrap();
        assert_eq!((result.actual_bytes, result.first_difference), (n, None));
        file.set_len(n - 1).unwrap();
        let err = exact(file, n, &data[..]).await.err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn extra_output_is_counted_through_eof_or_a_late_read_error() {
        let file = Arc::new(tempfile::tempfile().unwrap());
        file.write_all_at(b"ok", 0).unwrap();
        let extra = (3 << 20) + 31;
        let input = |prefix: &'static [u8]| prefix.chain(tokio::io::repeat(0).take(extra));
        for (prefix, at) in [(b"ok".as_slice(), 3), (b"no".as_slice(), 1)] {
            let result = exact(file.clone(), 2, input(prefix)).await.unwrap();
            assert_eq!(result.actual_bytes, 2 + extra);
            assert_eq!(result.first_difference, Some(at));
        }
        // Reading a directory on Linux or macOS fails. A late I/O error cannot yield a valid count.
        let failing = tokio::fs::File::from_std(File::open(".").unwrap());
        assert!(exact(file, 2, input(b"ok").chain(failing)).await.is_err());
    }
}
