//! Allocated pages can be all zero even when the filesystem reports data.
//! Sampling decides whether to inspect the seed. It never proves a hole.
use std::{fs::File, ops::Range, os::unix::fs::FileExt, time::Instant};

const PAGE: usize = 4096;
const ZERO: [u8; PAGE] = [0; PAGE];

// The fixed length lets the compiler vectorize the OR across a page.
// A result of zero proves every byte was zero. Keep the slice comparison
// for the short tail and for builds without loop optimizations.
fn has_data(block: &[u8]) -> bool {
    if cfg!(debug_assertions) || block.len() != PAGE {
        return block != &ZERO[..block.len()];
    }
    // Check 64-byte cache lines with vectorized OR and short-circuit on the
    // first non-zero line so dense pages with a leading zero byte exit early.
    block.as_chunks::<64>().0.iter().any(|line| {
        line.as_chunks::<8>()
            .0
            .iter()
            .fold(0_u64, |bits, &word| bits | u64::from_ne_bytes(word))
            != 0
    })
}

/// Only used for repeated copies of a large in-memory seed. Failure to
/// detect a useful layout falls back to copying the full logical range.
pub(super) fn data(file: &File, len: u64, deadline: Instant) -> Option<Vec<Range<u64>>> {
    if len < 2 * 1024 * 1024 {
        return None;
    }
    let stride = len / (8 * PAGE as u64);
    let mut sample = [0; PAGE];
    let mut empty = 0;
    for i in 0..8 {
        // Vary the position within each eighth to avoid always sampling
        // the header in a table of fixed-size blocks.
        let page = stride * i + (i * 17 + 3) % stride;
        file.read_exact_at(&mut sample, page * PAGE as u64).ok()?;
        empty += usize::from(sample == ZERO);
    }
    if empty < 2 {
        return None;
    }
    let mut buf = vec![0; 128 * 1024];
    let mut spans: Vec<Range<u64>> = Vec::new();
    let mut at = 0;
    while at < len {
        if Instant::now() >= deadline {
            return None;
        }
        let count = buf.len().min((len - at) as usize);
        file.read_exact_at(&mut buf[..count], at).ok()?;
        for block in buf[..count].chunks(PAGE) {
            let end = at + block.len() as u64;
            // Compare every byte, including the final partial page.
            if has_data(block) {
                if let Some(last) = spans.last_mut().filter(|range| range.end == at) {
                    last.end = end;
                } else if spans.len() < 512 {
                    spans.push(at..end);
                } else {
                    return None;
                }
            }
            at = end;
        }
    }
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn detect_nonzero_bytes_even_when_distinct_lanes_would_cancel() {
        let mut buf = [0; PAGE + 1];
        for i in 0..PAGE {
            assert!(!has_data(&buf[1..=i + 1]));
            buf[i + 1] = 0xff;
            assert!(has_data(&buf[1..=i + 1]));
            assert!(has_data(&buf[1..]));
            buf[i + 1] = 0;
        }
        // Identical nonzero words must not cancel (for instance with XOR).
        for i in (0..PAGE).step_by(64) {
            buf[1 + i] = 0x80;
        }
        assert!(has_data(&buf[1..]));
    }

    #[test]
    fn sample_never_hides_an_unsampled_byte_or_a_partial_tail() {
        let file = tempfile::tempfile().unwrap();
        let size = 2 * 1024 * 1024 + 19;
        let mut bytes = vec![0; size];
        let by = Instant::now() + Duration::from_secs(10);
        file.write_all_at(&bytes, 0).unwrap();
        assert!(data(&file, size as u64, by).unwrap().is_empty());
        for pos in [0, 2 * PAGE - 1, 23 * PAGE + 3, size - 1] {
            bytes[pos] = 9;
        }
        file.write_all_at(&bytes, 0).unwrap();
        let ranges = data(&file, size as u64, by).unwrap();
        assert_eq!(ranges, vec![0..8192, 94208..98304, 2097152..2097171]);
        bytes.fill(1);
        file.write_all_at(&bytes, 0).unwrap();
        assert!(data(&file, size as u64, by).is_none());
    }
}
