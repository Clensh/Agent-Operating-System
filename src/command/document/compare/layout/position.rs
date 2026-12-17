use super::{Stream, vector};
use std::time::Instant;

// A complete array child before a mismatch is already proven. Map both
// its array opener and the last covered byte to the actual input. Check
// the precise starting cursor, even for nested and reordered objects.
pub(in crate::command::document::compare) fn locate(
    doc: &[u8],
    start: usize,
    first: usize,
    stop: usize,
    deadline: Instant,
) -> Option<usize> {
    if !vector::available() || first == 0 || first >= stop || stop > doc.len() {
        return None;
    }
    // SAFETY: Runtime detection checked the features used by Stream.
    unsafe { positions(doc, start, first, stop, deadline) }
}

#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "avx2,popcnt,pclmulqdq")
)]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
unsafe fn positions(
    doc: &[u8],
    start: usize,
    first: usize,
    stop: usize,
    deadline: Instant,
) -> Option<usize> {
    let mut stream = Stream::new(doc);
    let mut significant = 0;
    let mut offset = 0;
    while !stream.data.is_empty() {
        if offset % (64 * 1024) == 0 && Instant::now() >= deadline {
            return None;
        }
        let (_, skip) = stream.block()?;
        let next = significant + skip.count_zeros() as usize;
        let position = |rank: usize| {
            let mut bits = !skip;
            for _ in 1..rank - significant {
                bits &= bits - 1;
            }
            offset + bits.trailing_zeros() as usize + 1
        };
        if significant < first && first <= next && position(first) != start {
            return None;
        }
        if stop <= next {
            return Some(position(stop));
        }
        significant = next;
        offset += 64;
    }
    None
}
