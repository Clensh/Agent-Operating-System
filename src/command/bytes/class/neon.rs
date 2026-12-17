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
            super::band::find(
                set,
                bytes,
                reverse,
                #[inline(always)]
                |part| {
                    super::find::<16, 4>(set, part, outside, reverse, |block| {
                        flags(vmvnq_u8(hits(block, table)))
                    })
                },
                |rule, part| locate(rule, part, outside, reverse),
            )
        }
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn matches(block: &[u8; 16], rule: (uint8x16_t, uint8x16_t)) -> uint8x16_t {
    // SAFETY: Each block contains 16 initialized bytes.
    let input = unsafe { vld1q_u8(block.as_ptr()) };
    vceqq_u8(vandq_u8(input, rule.0), rule.1)
}

#[inline]
#[target_feature(enable = "neon")]
fn flags(bits: uint8x16_t) -> u64 {
    // Shifting and narrowing each 16-bit pair keeps four bits from each byte.
    let packed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(bits));
    vget_lane_u64::<0>(vreinterpret_u64_u8(packed))
}

#[derive(Clone, Copy)]
struct Interval {
    bits: uint8x16_t,
    start: uint8x16_t,
    len: uint8x16_t,
}
impl Interval {
    #[inline]
    #[target_feature(enable = "neon")]
    fn new(b: super::band::Band) -> Self {
        Self {
            bits: vdupq_n_u8(b.bits),
            start: vdupq_n_u8(b.start),
            len: vdupq_n_u8(b.len),
        }
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn accepts(self, block: &[u8; 16]) -> uint8x16_t {
        // SAFETY: Each block contains 16 initialized bytes.
        let input = unsafe { vld1q_u8(block.as_ptr()) };
        vcltq_u8(vsubq_u8(vandq_u8(input, self.bits), self.start), self.len)
    }
}

// Keep the four-vector loop out of the near-hit path.
#[inline(never)]
#[target_feature(enable = "neon")]
fn locate(f: super::band::Band, bytes: &[u8], outside: bool, reverse: bool) -> Option<u64> {
    if f.len == 1 {
        let rule = (vdupq_n_u8(f.bits), vdupq_n_u8(f.start));
        scan(bytes, outside != f.inverted, reverse, |part| {
            matches(part, rule)
        })
    } else if f.bits == u8::MAX {
        let rule = Interval::new(super::band::Band { bits: u8::MAX, ..f });
        scan(bytes, outside != f.inverted, reverse, |part| {
            rule.accepts(part)
        })
    } else {
        let rule = Interval::new(f);
        scan(bytes, outside != f.inverted, reverse, |part| {
            rule.accepts(part)
        })
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn scan(
    bytes: &[u8],
    invert: bool,
    reverse: bool,
    select: impl Fn(&[u8; 16]) -> uint8x16_t,
) -> Option<u64> {
    let flip = if invert { u64::MAX } else { 0 };
    super::band::wide::<64, 16, 4, _>(
        bytes,
        reverse,
        select,
        |a, b| {
            if invert {
                vandq_u8(a, b)
            } else {
                vorrq_u8(a, b)
            }
        },
        |m| flags(m) ^ flip,
    )
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn counts<const N: usize>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    if bytes.len() >= super::field::MIN_BYTES
        && let Some(bands) = super::band::all(masks)
    {
        if bands.iter().all(|b| b.len == 1) {
            let rules = bands.map(|f| (vdupq_n_u8(f.bits), vdupq_n_u8(f.start)));
            return tally(
                masks,
                bytes,
                |j, block| matches(block, rules[j]),
                |j| bands[j].inverted,
            );
        }
        if N == 1 && bands[0].bits == u8::MAX {
            let rule = Interval::new(super::band::Band {
                bits: u8::MAX,
                ..bands[0]
            });
            return tally(
                masks,
                bytes,
                |_, block| rule.accepts(block),
                |_| bands[0].inverted,
            );
        }
        let rules = bands.map(|b| Interval::new(b));
        return tally(
            masks,
            bytes,
            |i, block| rules[i].accepts(block),
            |i| bands[i].inverted,
        );
    }
    let tables = masks.map(|m| {
        // SAFETY: Each mask contains two full 16-byte banks.
        unsafe { vld1q_u8_x2(m.as_ptr()) }
    });
    tally(masks, bytes, |j, block| hits(block, tables[j]), |_| false)
}

#[inline]
#[target_feature(enable = "neon")]
fn tally<const N: usize>(
    masks: [&Mask; N],
    bytes: &[u8],
    select: impl Fn(usize, &[u8; 16]) -> uint8x16_t,
    complement: impl Fn(usize) -> bool,
) -> [u64; 4] {
    const W: usize = 4;
    let (blocks, tail) = bytes.as_chunks::<16>();
    let mut result = [0; 4];
    // Multiple independent accumulators let loads overlap. Subtracting
    // a true lane adds one, so reset after at most 255 increments.
    for batch in blocks.chunks(W * 255) {
        let (groups, rest) = batch.as_chunks::<W>();
        let mut sums = [[vdupq_n_u8(0); N]; W];
        for block in groups {
            for (lane, input) in sums.iter_mut().zip(block) {
                for (j, value) in lane.iter_mut().enumerate() {
                    *value = vsubq_u8(*value, select(j, input));
                }
            }
        }
        for (lane, block) in sums.iter_mut().zip(rest) {
            for (j, value) in lane.iter_mut().enumerate() {
                *value = vsubq_u8(*value, select(j, block));
            }
        }
        for total in sums {
            for j in 0..N {
                result[j] += u64::from(vaddlvq_u8(total[j]));
            }
        }
    }
    for j in 0..N {
        if complement(j) {
            result[j] = (bytes.len() - tail.len()) as u64 - result[j];
        }
        result[j] += Query::Count.scalar(masks[j], tail);
    }
    result
}
