//! Prove that a bitmap is one interval, possibly repeated with one bit
//! flipped. For example, A–Z and a–z differ only in bit 5. Their union
//! needs one mask, a wrapping subtraction and an unsigned comparison.
use super::{Mask, field};

#[cfg(test)]
#[path = "band_tests.rs"]
mod tests;

#[derive(Clone, Copy, Default)]
pub(super) struct Band {
    pub bits: u8,
    pub start: u8,
    pub len: u8,
    pub inverted: bool,
}

impl Band {
    fn recognize(mask: &Mask) -> Option<Self> {
        // Bit zero follows bit 255. Each transition starts or ends
        // a half-open interval. A fifth rules out either form.
        let inverted = mask[31] & 128 != 0;
        let mut previous = u64::from(inverted);
        let mut edges = [0u8; 4];
        let mut n = 0;
        for (i, &part) in mask.as_chunks::<8>().0.iter().enumerate() {
            let word = u64::from_le_bytes(part);
            let mut changes = word ^ ((word << 1) | previous);
            previous = word >> 63;
            while changes != 0 {
                *edges.get_mut(n)? = (i * 64) as u8 + changes.trailing_zeros() as u8;
                n += 1;
                changes &= changes - 1;
            }
        }
        let [a, b, c, d] = edges;
        let bits = match n {
            2 => 255,
            4 => {
                let bit = c - a;
                // The first interval must lie entirely in the zero
                // half of one period. The second must be its exact copy.
                if !bit.is_power_of_two() || d - c != b - a || a & bit != 0 || (a ^ (b - 1)) >= bit
                {
                    return None;
                }
                !bit
            }
            _ => return None,
        };
        Some(Self {
            bits,
            start: a,
            len: b - a,
            inverted,
        })
    }
}

// Classify each mask once. Fields are one-element intervals after
// masking, so the batch can still use pure equality when every len is 1.
#[inline(never)]
pub(super) fn all<const N: usize>(masks: [&Mask; N]) -> Option<[Band; N]> {
    let mut bands = [Band::default(); N];
    for (band, mask) in bands.iter_mut().zip(masks) {
        *band = if let Some(field) = field::Field::recognize(mask) {
            Band {
                bits: field.bits,
                start: field.value,
                len: 1,
                inverted: field.inverted,
            }
        } else {
            // Three or more simultaneous intervals cost more registers
            // than the shared table lookup on NEON. Fixed fields still fit.
            if cfg!(target_arch = "aarch64") && N > 2 {
                return None;
            }
            Band::recognize(mask)?
        };
    }
    Some(bands)
}

// Start with the existing table. Only compile a rule after the
// prefix misses. Neither path revisits a byte in the preceding part.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[inline(always)]
pub(super) fn find(
    set: &Mask,
    bytes: &[u8],
    reverse: bool,
    ordinary: impl Fn(&[u8]) -> u64,
    fast: impl FnOnce(Band, &[u8]) -> Option<u64>,
) -> u64 {
    // Shape recognition costs more than a short scan on AVX2.
    const PREFIX: usize = if cfg!(target_arch = "aarch64") {
        1024
    } else {
        4096
    };
    if bytes.len() < field::MIN_BYTES {
        return ordinary(bytes);
    }
    let cut = if reverse {
        bytes.len() - PREFIX
    } else {
        PREFIX
    };
    let Some((a, b)) = bytes.split_at_checked(cut) else {
        return ordinary(bytes);
    };
    let (edge, rest) = if reverse { (b, a) } else { (a, b) };
    let at = ordinary(edge);
    if at != 0 {
        return if reverse { cut as u64 + at } else { at };
    }
    let found = all([set])
        .and_then(|[rule]| fast(rule, rest))
        .unwrap_or_else(|| ordinary(rest));
    if reverse || found == 0 {
        found
    } else {
        found + cut as u64
    }
}

// A long search has already missed its prefix. Combine four
// vectors into one yes/no test. Only materialize individual positions
// for the block containing the answer.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[inline]
// Inherit AVX2 in the per-block closure so vector arguments stay
// in registers even in a portable binary.
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "avx2"))]
pub(super) fn wide<const N: usize, const LANES: usize, const BITS: u32, V: Copy>(
    bytes: &[u8],
    reverse: bool,
    load: impl Fn(&[u8; LANES]) -> V,
    combine: impl Fn(V, V) -> V,
    flags: impl Fn(V) -> u64,
) -> Option<u64> {
    const {
        assert!(N == LANES * 4 && LANES * BITS as usize <= 64);
    }
    let last = bytes.last_chunk::<N>()?;
    Some(super::visit(bytes, last, reverse, |block| {
        let parts = block.as_chunks::<LANES>().0;
        let vectors = [
            load(&parts[0]),
            load(&parts[1]),
            load(&parts[2]),
            load(&parts[3]),
        ];
        let head = combine(vectors[0], vectors[1]);
        let tail = combine(vectors[2], vectors[3]);
        if flags(combine(head, tail)) == 0 {
            return None;
        }
        for i in 0..4 {
            let at = if reverse { 3 - i } else { i };
            let hits = flags(vectors[at]);
            if hits != 0 {
                return Some((at * LANES) as u64 + super::position::<BITS>(hits, reverse));
            }
        }
        None
    }))
}
