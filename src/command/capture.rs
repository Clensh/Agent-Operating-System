use super::LOG_WINDOW as HALF;
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(target_os = "linux")]
mod trim;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Log,
    Discovery,
}

// Discovery must deliver the entire plan as valid UTF-8. Drain an oversized
// response but never expose its prefix as a runnable list of commands.
async fn discovery(mut pipe: impl AsyncRead + Unpin) -> std::io::Result<(String, bool)> {
    const MAX: usize = 1 << 20;
    let mut bytes = Vec::new();
    (&mut pipe)
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > MAX {
        tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
        return Ok((String::new(), true));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| std::io::Error::other("discovery stdout must be UTF-8"))?;
    Ok((text, false))
}

pub(super) async fn collect(
    pipe: impl AsyncRead + Unpin + std::os::fd::AsFd,
    observe: impl Fn(&[u8]),
    format: Format,
    producer: &super::pipe::Producer,
) -> std::io::Result<(String, bool)> {
    if format == Format::Discovery {
        return discovery(pipe).await;
    }
    #[cfg(target_os = "linux")]
    let trim = trim::backlog();
    #[cfg(not(target_os = "linux"))]
    let trim = |_: &mut _| false;
    log(pipe, observe, |pipe| producer.bulk(pipe), trim).await
}

// The prefix stays in place. After the buffer fills, read directly into the
// oldest part of the tail. No shifting or copying on the hot path.
async fn log<P: AsyncRead + Unpin>(
    mut pipe: P,
    observe: impl Fn(&[u8]),
    burst: impl Fn(&P) -> bool,
    mut trim: impl FnMut(&mut P) -> bool,
) -> std::io::Result<(String, bool)> {
    // Most commands use neither the whole prefix nor the tail. Only grow
    // the ring after the first short read buffer fills.
    let mut bytes = vec![0; 512];
    // Only sizes before clipping and the two growth thresholds matter.
    let (mut cursor, mut total) = (0, 0usize);
    loop {
        // Once a bulk stream is clipped, a skip must be followed by a
        // full window. Never join two discontinuous parts of the log.
        if bytes.len() > HALF * 2 && trim(&mut pipe) {
            let tail = &mut bytes[HALF..HALF * 2];
            pipe.read_exact(tail).await?;
            observe(tail);
            // Recheck the backlog after at most two windows. The old
            // contents beyond the new suffix are no longer relevant.
            bytes.truncate(HALF * 3);
            cursor = HALF * 2;
            continue;
        }
        let n = pipe.read(&mut bytes[cursor..]).await?;
        if n == 0 {
            break;
        }
        observe(&bytes[cursor..cursor + n]);
        total = total.saturating_add(n);
        cursor += n;
        if cursor == bytes.len() {
            if bytes.len() < HALF * 2 {
                bytes.resize(HALF * 2, 0);
                continue;
            }
            // Sample only long logs. At the first check the producer may
            // still be blocked in its first megabyte-sized write.
            if (total == super::OBSERVED_PREFIX || total == 2 << 20)
                && bytes.len() == HALF * 2
                && burst(&pipe)
            {
                // Leave the last retained bytes in place until the first large
                // read completes. Short logs never allocate the wider ring.
                bytes.resize(HALF + (64 << 10), 0);
            } else {
                cursor = HALF;
            }
        }
    }
    if total <= HALF * 2 {
        bytes.truncate(total);
        let text = String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        return Ok((text, false));
    }
    let tail = if cursor >= HALF * 2 {
        &bytes[cursor - HALF..cursor]
    } else {
        bytes[HALF..].rotate_left(cursor - HALF);
        &bytes[bytes.len() - HALF..]
    };
    let text = format!(
        "{}\n[output truncated]\n{}",
        String::from_utf8_lossy(&bytes[..HALF]),
        String::from_utf8_lossy(tail)
    );
    Ok((text, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_requires_complete_utf8_within_the_limit() {
        let exact = vec![b'x'; 1 << 20];
        let (body, clipped) = discovery(&exact[..]).await.unwrap();
        assert!(!clipped);
        assert_eq!(body.as_bytes(), exact);
        let bytes = vec![b'x'; (1 << 20) + 32];
        let mut reader = &bytes[..];
        assert_eq!(discovery(&mut reader).await.unwrap(), (String::new(), true));
        assert!(reader.is_empty());
        assert!(discovery(&[0xFF][..]).await.is_err());
    }

    #[tokio::test]
    async fn quiet_commands_do_not_retain_a_full_log_window() {
        for size in [0, 1, 120, 511, 512, 513, 1024, 1025] {
            let input = "x".repeat(size);
            let (output, clipped) = log(input.as_bytes(), |_| {}, |_| false, |_| false)
                .await
                .unwrap();
            assert!(!clipped);
            assert_eq!(output, input);
            if size < 512 {
                assert!(
                    output.capacity() <= 1024,
                    "reserved {} bytes",
                    output.capacity()
                );
            }
        }
        let mut split = vec![b'x'; 511];
        split.extend_from_slice("🦀".as_bytes());
        split.push(255);
        let (output, clipped) = log(split.as_slice(), |_| {}, |_| false, |_| false)
            .await
            .unwrap();
        assert_eq!(output, String::from_utf8_lossy(&split));
        assert!(!clipped);
    }

    async fn checked_log(input: &[u8], grow_at: usize) -> usize {
        use std::cell::Cell;
        let seen = Cell::new(0);
        let reads = Cell::new(0);
        let (output, clipped) = log(
            input,
            |chunk| {
                let end = seen.get() + chunk.len();
                assert_eq!(chunk, &input[seen.get()..end]);
                seen.set(end);
                reads.set(reads.get() + 1);
            },
            |_| seen.get() == grow_at,
            |_| false,
        )
        .await
        .unwrap();
        assert_eq!(seen.get(), input.len());
        assert_eq!(clipped, input.len() > 8192);
        if clipped {
            let expected = [
                &input[..4096],
                b"\n[output truncated]\n",
                &input[input.len() - 4096..],
            ]
            .concat();
            assert_eq!(output.as_bytes(), expected);
        } else {
            assert_eq!(output.as_bytes(), input);
        }
        reads.get()
    }

    #[tokio::test]
    async fn burst_capture_keeps_exact_ends_and_drains_every_byte() {
        let input = b"abcdefghijklmnopqrstuvw".repeat(26_000);
        for size in [0, 4095, 8192, 8193, 24512, 513_377, input.len()] {
            checked_log(&input[..size], 0).await;
        }
    }

    #[tokio::test]
    async fn trimmed_bursts_replace_the_whole_live_window_or_fail_closed() {
        let input = b"abcdefghijklmnopqrstuvwxyz0123456789!".repeat(25_000);
        for keep in [4095, 4096, 4097, 8191, 8192, 8193, 12_289, 91_777] {
            let mut trimmed = false;
            let live = std::cell::RefCell::new(Vec::new());
            let result = log(
                &input[..],
                |chunk| live.borrow_mut().extend_from_slice(chunk),
                |_| true,
                |remaining| {
                    if trimmed || remaining.len() <= keep {
                        return false;
                    }
                    *remaining = &remaining[remaining.len() - keep..];
                    trimmed = true;
                    true
                },
            )
            .await;
            assert!(trimmed);
            if keep < 4096 {
                assert_eq!(
                    result.unwrap_err().kind(),
                    std::io::ErrorKind::UnexpectedEof
                );
                continue;
            }
            let (output, clipped) = result.unwrap();
            let tail = &input[input.len() - 4096..];
            assert!(clipped);
            assert_eq!(
                output.as_bytes(),
                [&input[..4096], b"\n[output truncated]\n", tail].concat()
            );
            assert!(live.into_inner().ends_with(tail));
        }
    }

    #[tokio::test]
    async fn late_bursts_leave_the_exact_tail_and_reduce_read_calls() {
        let input = b"abcdefghijklmnopqrstuvwxyz0123456789!".repeat(65_536);
        // Growing leaves the previous 4 KiB in place until the first wrap.
        let wrap = (64 << 10) - 4096;
        for start in [512 << 10, 2 << 20] {
            for extra in [0, 1, 4095, 4096, 4097, wrap - 1, wrap, wrap + 1] {
                checked_log(&input[..start + extra], start).await;
            }
            let reads = checked_log(&input[..start + (128 << 10) + 369], start).await;
            assert!(
                reads < start / 4096 + 8,
                "{reads} reads after resizing at {start}"
            );
        }
    }
}
