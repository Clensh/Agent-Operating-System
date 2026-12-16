//! Treat the 32 bitmap bytes as two shuffle tables. The top bit selects
//! a table, the next four choose a row, and the low three choose a bit.
use super::{Mask, Query};
use core::arch::x86_64::*;

pub(super) const MIN_BYTES: usize = 64;
pub(super) fn available() -> bool {
    super::super::cpu::wide()
}

struct Tables {
    lo: __m256i,
    hi: __m256i,
}

impl Tables {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn load(mask: &Mask) -> Self {
        // SAFETY: Each half of the mask contains 16 readable bytes.
        unsafe {
            let p = mask.as_ptr();
            Self {
                lo: _mm256_broadcastsi128_si256(_mm_loadu_si128(p.cast())),
                hi: _mm256_broadcastsi128_si256(_mm_loadu_si128(p.add(16).cast())),
            }
        }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn misses<const ASCII: bool>(&self, chunk: &[u8; 32]) -> __m256i {
        // SAFETY: Each chunk covers exactly 32 bytes. No alignment is assumed.
        let data = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
        let low = _mm256_set1_epi8(15);
        // The mask after the shift discards bits from the neighbouring
        // byte as well as the bank bit.
        let rows = _mm256_and_si256(_mm256_srli_epi16::<3>(data), low);
        let bit = _mm256_set1_epi64x(i64::from_le_bytes([1, 2, 4, 8, 16, 32, 64, 128]));
        let a = _mm256_shuffle_epi8(self.lo, rows);
        let (table, bits) = if ASCII {
            // PSHUFB automatically clears the bit for every byte >= 128.
            (a, _mm256_shuffle_epi8(bit, data))
        } else {
            let b = _mm256_shuffle_epi8(self.hi, rows);
            (
                _mm256_blendv_epi8(a, b, data),
                _mm256_shuffle_epi8(bit, _mm256_and_si256(data, low)),
            )
        };
        _mm256_cmpeq_epi8(_mm256_and_si256(table, bits), _mm256_setzero_si256())
    }
}

#[inline]
fn ascii(m: &Mask) -> bool {
    m[16..].iter().all(|&b| b == 0)
}

// A mask containing every byte above ASCII is the complement of an
// ASCII-only query. Count the smaller domain and invert the result once.
#[inline]
pub(super) fn one_bank(m: &Mask) -> bool {
    ascii(m) || m[16..].iter().all(|&b| b == 255)
}

#[target_feature(enable = "avx2")]
pub(super) fn run(q: Query, mask: &Mask, bytes: &[u8]) -> u64 {
    match q {
        Query::Count => counts([mask], bytes)[0],
        Query::Find { outside, reverse } => {
            let table = Tables::load(mask);
            if ascii(mask) {
                super::find::<32, 1>(mask, bytes, outside, reverse, |block| {
                    u64::from(_mm256_movemask_epi8(table.misses::<true>(block)) as u32)
                })
            } else {
                super::find::<32, 1>(mask, bytes, outside, reverse, |block| {
                    u64::from(_mm256_movemask_epi8(table.misses::<false>(block)) as u32)
                })
            }
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn counts<const N: usize>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    if masks.iter().all(|m| one_bank(m)) {
        parallel::<N, true>(masks, bytes)
    } else {
        parallel::<N, false>(masks, bytes)
    }
}

// Decode each input block once, then test each bitmap independently.
// Keep at most four tables in flight to limit register pressure.
#[inline]
#[target_feature(enable = "avx2")]
fn parallel<const N: usize, const ASCII: bool>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    let (blocks, tail) = bytes.as_chunks::<32>();
    let tables = masks.map(|m| {
        let mut table = Tables::load(m);
        if ASCII {
            // The high half is either all zeros or all ones. Complement
            // just the low table in the latter case. High bytes always
            // count as misses, and are included when reading the result.
            table.lo = _mm256_xor_si256(table.lo, _mm256_set1_epi8(m[16] as i8));
        }
        table
    });
    let zero = _mm256_setzero_si256();
    let mut total = [zero; N];
    // Each miss contributes 0xff. Subtracting adds one to that
    // lane. Fold before an eighth bit can overflow.
    for part in blocks.chunks(255) {
        let mut lanes = [zero; N];
        for block in part {
            for i in 0..N {
                lanes[i] = _mm256_sub_epi8(lanes[i], tables[i].misses::<ASCII>(block));
            }
        }
        for i in 0..N {
            total[i] = _mm256_add_epi64(total[i], _mm256_sad_epu8(lanes[i], zero));
        }
    }
    let mut result = [0; 4];
    for i in 0..N {
        // SAFETY: Both types are 256 bits with no invalid bit patterns.
        let misses: [u64; 4] = unsafe { core::mem::transmute(total[i]) };
        let misses = misses.into_iter().sum::<u64>();
        let hits = if ASCII && masks[i][16] != 0 {
            misses
        } else {
            (blocks.len() * 32) as u64 - misses
        };
        result[i] = hits + Query::Count.scalar(masks[i], tail);
    }
    result
}
