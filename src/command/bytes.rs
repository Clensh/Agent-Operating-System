//! Locate a byte-level difference without allocating or using a digest.
//! Kept independent of std so native tests can link this same implementation.

#[path = "bytes/batch.rs"]
pub(crate) mod batch;
#[path = "bytes/class.rs"]
pub(crate) mod class;
#[path = "bytes/reduce.rs"]
pub(crate) mod reduce;
#[path = "bytes/runs.rs"]
pub(crate) mod runs;

// Only scan the first unequal block. Little endian puts the earliest
// changed byte in the lowest bits, irrespective of the machine's byte order.
#[inline(always)]
fn scan(mut left: &[u8], mut right: &[u8]) -> Option<usize> {
    let len = left.len();
    while let (Some((a, x)), Some((b, y))) = (
        left.split_first_chunk::<8>(),
        right.split_first_chunk::<8>(),
    ) {
        let mask = u64::from_le_bytes(*a) ^ u64::from_le_bytes(*b);
        if mask != 0 {
            return Some(len - left.len() + mask.trailing_zeros() as usize / 8);
        }
        left = x;
        right = y;
    }
    left.iter()
        .zip(right)
        .position(|(x, y)| x != y)
        .map(|p| len - left.len() + p)
}

// A fixed-size XOR reduction vectorizes without requiring aligned inputs.
#[inline(always)]
fn differ<const N: usize>(x: &[u8; N], y: &[u8; N]) -> bool {
    // Checked builds can use the compiler's array comparison directly.
    // The freestanding release SDK has no libc to supply bcmp.
    if cfg!(debug_assertions) {
        x != y
    } else {
        x.iter().zip(y).fold(0_u8, |bits, (&a, &b)| bits | (a ^ b)) != 0
    }
}

#[inline(always)]
fn locate<const N: usize>(a: &[u8], b: &[u8]) -> Option<usize> {
    let mut at = 0;
    for (x, y) in a.as_chunks::<N>().0.iter().zip(b.as_chunks::<N>().0) {
        if differ(x, y) {
            return scan(x, y).map(|i| at + i);
        }
        at += N;
    }
    // Compare the final partial block by overlapping bytes already proved
    // equal. Never read beyond the end, even on a page boundary.
    if at != a.len() {
        if let (Some(x), Some(y)) = (a.last_chunk::<N>(), b.last_chunk::<N>()) {
            if differ(x, y) {
                return scan(x, y).map(|i| a.len() - N + i);
            }
        } else {
            return scan(a, b);
        }
    }
    None
}

#[cfg(target_arch = "x86_64")]
// cpufeatures 0.2 is shared with sha2. Its detection macro still uses
// u8::max_value() for the uninitialized state on Rust 1.99.
#[allow(deprecated)]
mod cpu {
    cpufeatures::new!(avx2, "avx2");
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    // A first feature probe can cost more than an entire short scan on a
    // virtual CPU. Estimate work across calls, even when lengths vary.
    const PROBE: usize = 4096;
    static WORK: AtomicUsize = AtomicUsize::new(0);

    // Comparisons and simple reductions already use SSE2 in the baseline.
    // They need more input to repay detection than bitmap classification.
    #[inline]
    pub(super) fn packed(n: usize) -> bool {
        wide(n / 64)
    }

    #[inline]
    pub(super) fn wide(cost: usize) -> bool {
        cfg!(target_feature = "avx2") || (due(&WORK, cost) && avx2::get())
    }

    // Only the feature check authorizes AVX2. Losing an update can delay
    // the probe, so there is no need to spin or publish data between calls.
    #[inline]
    fn due(counter: &AtomicUsize, cost: usize) -> bool {
        let work = counter.load(Relaxed);
        work >= PROBE || charge(counter, work, cost)
    }

    #[cold]
    fn charge(counter: &AtomicUsize, work: usize, cost: usize) -> bool {
        let spent = work + cost.min(PROBE - work);
        let _ = counter.compare_exchange(work, spent, Relaxed, Relaxed);
        spent == PROBE
    }

    #[test]
    fn work_accumulates_without_overflow_or_rolling_back_on_a_stale_sample() {
        let work = AtomicUsize::new(0);
        assert!(!due(&work, 0));
        assert!(!due(&work, PROBE - 2));
        assert!(!due(&work, 1));
        assert!(due(&work, 1));
        charge(&work, PROBE - 2, 1);
        assert!(due(&work, 0));
        let other = AtomicUsize::new(1);
        assert!(due(&other, usize::MAX));
        assert_eq!(other.load(Relaxed), PROBE);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn wide(a: &[u8], b: &[u8]) -> Option<usize> {
    compare::<128>(a, b)
}

pub(crate) fn difference(a: &[u8], b: &[u8]) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if a.len() >= 128 && b.len() >= 128 && cpu::packed(a.len().min(b.len())) {
        // SAFETY: Both hardware support and OS support for AVX2 were checked above.
        return unsafe { wide(a, b) };
    }
    compare::<64>(a, b)
}

#[inline(always)]
fn compare<const W: usize>(a: &[u8], b: &[u8]) -> Option<usize> {
    let n = a.len().min(b.len());
    let left = &a[..n];
    let right = &b[..n];
    let pos = if n >= W {
        locate::<W>(left, right)
    } else {
        locate::<32>(left, right)
    };
    pos.or_else(|| (a.len() != b.len()).then_some(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatch_is_exact_across_blocks_tails_and_unaligned_starts() {
        let check = |a: &[u8], b: &[u8], expected| {
            assert_eq!(difference(a, b), expected);
            assert_eq!(compare::<64>(a, b), expected);
            assert_eq!(compare::<128>(a, b), expected);
        };
        let data = (0..16817).map(|i| (i * 193) as u8).collect::<Vec<_>>();
        let mut copy = vec![0];
        copy.extend_from_slice(&data);
        let other = &mut copy[1..];
        for n in [
            0, 1, 15, 16, 17, 127, 128, 255, 256, 511, 512, 4095, 4096, 4097, 16817,
        ] {
            check(&data[..n], &other[..n], None);
            if n > 0 {
                check(&data[..n], &other[..n - 1], Some(n - 1));
                check(&data[..n - 1], &other[..n], Some(n - 1));
            }
        }
        for i in [
            0, 7, 15, 16, 17, 63, 64, 127, 255, 256, 511, 512, 1024, 4095, 4096, 8191, 8192, 16383,
            16816,
        ] {
            other[i] ^= 0x80;
            // A second difference must not cancel the first.
            if i + 1 < data.len() {
                other[i + 1] ^= 0x80;
            }
            check(&data, other, Some(i));
            check(&other[..=i], &data, Some(i));
            other.copy_from_slice(&data);
        }
    }
}
