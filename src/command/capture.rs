use tokio::io::{AsyncRead, AsyncReadExt};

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

// The prefix stays in place. After the buffer fills, read directly into the
// oldest part of the tail. No shifting or copying on the hot path.
pub(super) async fn collect(
    mut pipe: impl AsyncRead + Unpin,
    observe: impl Fn(&[u8]),
    format: Format,
) -> std::io::Result<(String, bool)> {
    if format == Format::Discovery {
        return discovery(pipe).await;
    }
    const HALF: usize = 4096;
    let mut bytes = vec![0; HALF * 2];
    let (mut cursor, mut total) = (0, 0usize);
    loop {
        let n = pipe.read(&mut bytes[cursor..]).await?;
        if n == 0 {
            break;
        }
        observe(&bytes[cursor..cursor + n]);
        total = total.saturating_add(n);
        cursor += n;
        if cursor == bytes.len() {
            cursor = HALF;
        }
    }
    if total <= bytes.len() {
        bytes.truncate(total);
        let text = String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        return Ok((text, false));
    }
    bytes[HALF..].rotate_left(cursor - HALF);
    let text = format!(
        "{}\n[output truncated]\n{}",
        String::from_utf8_lossy(&bytes[..HALF]),
        String::from_utf8_lossy(&bytes[HALF..])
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
    async fn burst_capture_keeps_exact_ends_and_drains_every_byte() {
        for size in [0, 4095, 8192, 8193, 24512, 513_377] {
            let input: String = (0..size).map(|i| (b'a' + (i % 23) as u8) as char).collect();
            let seen = std::cell::Cell::new(0);
            let (output, clipped) = collect(
                input.as_bytes(),
                |chunk| {
                    let end = seen.get() + chunk.len();
                    assert_eq!(chunk, &input.as_bytes()[seen.get()..end]);
                    seen.set(end);
                },
                Format::Log,
            )
            .await
            .unwrap();
            assert_eq!(seen.get(), size);
            assert_eq!(clipped, size > 8192);
            if clipped {
                assert_eq!(
                    output,
                    format!(
                        "{}\n[output truncated]\n{}",
                        &input[..4096],
                        &input[size - 4096..]
                    )
                );
            } else {
                assert_eq!(output, input);
            }
        }
    }
}
