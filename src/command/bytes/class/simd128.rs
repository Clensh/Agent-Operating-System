//! The WebAssembly shuffle clears out-of-range indices. Each row is
//! selected from exactly one bank, and the other contributes zero.
use super::{Mask, Query, find};
use core::arch::wasm32::*;

pub(super) fn run(q: Query, set: &Mask, bytes: &[u8]) -> u64 {
    if q == Query::Count
        && bytes.len() >= super::field::MIN_BYTES
        && let Some([band]) = super::band::all([set])
    {
        let (blocks, tail) = bytes.as_chunks::<16>();
        let bits = u8x16_splat(band.bits);
        let start = u8x16_splat(band.start);
        let len = u8x16_splat(band.len);
        let count = blocks
            .iter()
            .map(|block| {
                // SAFETY: The unaligned load covers this entire block.
                let input = unsafe { v128_load(block.as_ptr().cast()) };
                let distance = u8x16_sub(v128_and(input, bits), start);
                u8x16_bitmask(u8x16_lt(distance, len)).count_ones()
            })
            .sum::<u32>();
        let total = if band.inverted {
            (bytes.len() - tail.len()) as u32 - count
        } else {
            count
        };
        return u64::from(total) + q.scalar(set, tail);
    }
    // SAFETY: Both unaligned loads fit in the 32-byte mask.
    let (a, b) = unsafe {
        let start = set.as_ptr();
        (v128_load(start.cast()), v128_load(start.add(16).cast()))
    };
    if v128_any_true(b) {
        scan::<false>(q, set, bytes, a, b)
    } else {
        scan::<true>(q, set, bytes, a, b)
    }
}

fn scan<const ASCII: bool>(q: Query, set: &Mask, bytes: &[u8], a: v128, b: v128) -> u64 {
    let bit = u64x2_splat(u64::from_le_bytes([1, 2, 4, 8, 16, 32, 64, 128]));
    let misses = |block: &[u8; 16]| {
        // SAFETY: Each block contains exactly 16 initialized bytes.
        let data = unsafe { v128_load(block.as_ptr().cast()) };
        let row = v128_and(u16x8_shr(data, 3), u8x16_splat(31));
        let mut table = u8x16_swizzle(a, row);
        if !ASCII {
            let other = u8x16_swizzle(b, v128_xor(row, u8x16_splat(16)));
            table = v128_or(table, other);
        }
        let bits = u8x16_swizzle(bit, v128_and(data, u8x16_splat(7)));
        u32::from(u8x16_bitmask(u8x16_eq(
            v128_and(table, bits),
            u8x16_splat(0),
        )))
    };
    match q {
        Query::Count => {
            let (blocks, tail) = bytes.as_chunks::<16>();
            let count = blocks
                .iter()
                .map(|x| 16 - misses(x).count_ones())
                .sum::<u32>();
            u64::from(count) + q.scalar(set, tail)
        }
        Query::Find { outside, reverse } => find::<16, 1>(set, bytes, outside, reverse, |block| {
            u64::from(misses(block))
        }),
    }
}
