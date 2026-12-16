//! Count the input once for wide batches of independent predicates.
use super::{Check, Possible, Query};

// Building the table costs more than several independent SIMD scans.
// Require enough bytes and enough work to amortize clearing
// the table, reading the input and folding the 256 counters.
pub(super) fn useful(checks: &[Check], len: usize) -> bool {
    let (min_ops, min_bytes) = if cfg!(target_arch = "wasm32") {
        (6, 4 << 10)
    } else if cfg!(target_arch = "aarch64") {
        (16, 8 << 10)
    } else {
        (24, 16 << 10)
    };
    if checks.len() < min_ops || len < min_bytes || len > u32::MAX as usize {
        return false;
    }
    // On AVX2 a single shuffle bank still wins for wide ASCII
    // batches. This concerns the predicates, never a guess about input.
    #[cfg(target_arch = "x86_64")]
    if super::super::vector::use_for(len)
        && checks
            .iter()
            .all(|c| c.query != Query::Count || super::super::vector::one_bank(&c.mask))
    {
        return false;
    }
    let mut last = None;
    let mut scans = 0;
    for check in checks.iter().filter(|c| c.query == Query::Count) {
        if !super::redundant(last, &check.mask) {
            scans += 1;
            if scans >= min_ops {
                return true;
            }
        }
        last = Some(&check.mask);
    }
    false
}

fn frequencies(data: &[u8]) -> [u32; 256] {
    // Stripe the counters to avoid a dependency chain on repeated bytes.
    // The total across all lanes is at most u32::MAX.
    // The object is also linked without libc. Keep the fill in terms
    // of u32s to avoid lowering the initialization to external memset.
    let mut bins = [[core::hint::black_box(0_u32); 256]; 4];
    let (words, tail) = data.as_chunks::<4>();
    for word in words {
        for lane in 0..4 {
            bins[lane][usize::from(word[lane])] += 1;
        }
    }
    for &byte in tail {
        bins[0][usize::from(byte)] += 1;
    }
    let [mut all, b, c, d] = bins;
    for i in 0..256 {
        all[i] += b[i] + c[i] + d[i];
    }
    all
}

#[inline(never)]
pub(super) fn count(checks: &mut [Check], data: &[u8]) -> Possible {
    let freq = frequencies(data);
    let (rows, _) = freq.as_chunks::<8>();
    let mut possible = Possible([0; 32]);
    for (m, f) in possible.0.iter_mut().zip(rows) {
        for (i, &v) in f.iter().enumerate() {
            *m |= u8::from(v != 0) << i;
        }
    }
    for c in checks.iter_mut().filter(|c| c.query == Query::Count) {
        let mut partial = [0_u32; 8];
        for (&mask, row) in c.mask.iter().zip(rows) {
            for i in 0..8 {
                let member = u32::from((mask >> i) & 1);
                partial[i] += row[i] & member.wrapping_neg();
            }
        }
        let total = partial.iter().sum::<u32>();
        c.value += u64::from(total);
    }
    possible
}
