//! NEON can index both 16-byte banks with one table lookup.
use super::{Mask, Query};
use core::arch::aarch64::*;

pub(super) const MIN_BYTES: usize = 32;
pub(super) const fn use_for(_: usize) -> bool {
    cfg!(all(target_feature = "neon", target_endian = "little"))
}

#[inline]
#[target_feature(enable = "neon")]
fn hits(block: &[u8; 16], table: uint8x16x2_t) -> uint8x16_t {
    // SAFETY: The block has exactly 16 initialized bytes.
    let data = unsafe { vld1q_u8(block.as_ptr()) };
    let row = vqtbl2q_u8(table, vshrq_n_u8::<3>(data));
    let shift = vreinterpretq_s8_u8(vandq_u8(data, vdupq_n_u8(7)));
    vtstq_u8(row, vshlq_u8(vdupq_n_u8(1), shift))
}

#[target_feature(enable = "neon")]
pub(super) fn run(q: Query, set: &Mask, bytes: &[u8]) -> u64 {
    match q {
        Query::Count => counts([set], bytes)[0],
        Query::Find { outside, reverse } => {
            // SAFETY: The unaligned load covers two complete 16-byte banks.
            let table = unsafe { vld1q_u8_x2(set.as_ptr()) };
            // Shifting and narrowing each 16-bit pair keeps four bits
            // from each byte. Avoid two horizontal sums per block.
            super::find::<16, 4>(set, bytes, outside, reverse, |block| {
                let lanes = vreinterpretq_u16_u8(vmvnq_u8(hits(block, table)));
                let packed = vshrn_n_u16::<4>(lanes);
                vget_lane_u64::<0>(vreinterpret_u64_u8(packed))
            })
        }
    }
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn counts<const N: usize>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    const W: usize = 4;
    let (blocks, tail) = bytes.as_chunks::<16>();
    let tables = masks.map(|m| {
        // SAFETY: Each mask contains two full 16-byte banks.
        unsafe { vld1q_u8_x2(m.as_ptr()) }
    });
    let mut result = [0; 4];
    // Multiple independent accumulators let loads overlap. Subtracting
    // a true lane adds one, so reset after at most 255 increments.
    for batch in blocks.chunks(W * 255) {
        let (groups, rest) = batch.as_chunks::<W>();
        let mut sums = [[vdupq_n_u8(0); N]; W];
        for block in groups {
            for i in 0..W {
                for j in 0..N {
                    sums[i][j] = vsubq_u8(sums[i][j], hits(&block[i], tables[j]));
                }
            }
        }
        for (lane, block) in sums.iter_mut().zip(rest) {
            for j in 0..N {
                lane[j] = vsubq_u8(lane[j], hits(block, tables[j]));
            }
        }
        for total in sums {
            for j in 0..N {
                result[j] += u64::from(vaddlvq_u8(total[j]));
            }
        }
    }
    for j in 0..N {
        result[j] += Query::Count.scalar(masks[j], tail);
    }
    result
}
