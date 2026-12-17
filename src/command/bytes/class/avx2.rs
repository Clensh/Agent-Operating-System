//! Treat the 32 bitmap bytes as two shuffle tables. The top bit selects
//! a table, the next four choose a row, and the low three choose a bit.
use super::{Mask, Query};
use core::arch::x86_64::*;

pub(super) const MIN_BYTES: usize = 32;
// For fewer bytes, testing both tables costs less than inspecting the mask.
const CHECK_BANK: usize = 512;

pub(super) fn use_for(len: usize) -> bool {
    super::super::cpu::wide(len)
}

struct Tables {
    lo: __m256i,
    hi: __m256i,
}

impl Tables {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn prepare<const ASCII: bool>(mask: &Mask) -> Self {
        let mut table = Self::load(mask);
        if ASCII {
            // The one-table path always treats a high byte as a miss.
            table.lo = _mm256_xor_si256(table.lo, _mm256_set1_epi8(-i8::from(inverted(mask))));
        }
        table
    }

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

// Use the complement if the high half is all ones. When the input
// itself is ASCII, that half may be arbitrary. Invert the complete low
// table or none of it and reverse the same choice at the result.
#[inline]
fn inverted(m: &Mask) -> bool {
    m[16] == u8::MAX
}

#[inline]
pub(super) fn one_bank(m: &Mask) -> bool {
    ascii(m) || m[16..].iter().all(|&b| b == 255)
}

// Either overlapping 32-byte loads (up to 64 bytes) or overlapping
// 64-byte windows (up to 128) produce one bit per byte, in input order.
#[inline]
#[target_feature(enable = "avx2")]
fn short(q: Query, mask: &Mask, data: &[u8]) -> u64 {
    let (Some(a), Some(d)) = (data.first_chunk::<32>(), data.last_chunk::<32>()) else {
        return q.scalar(mask, data);
    };
    let table = Tables::load(mask);
    let bits = |block| u64::from(_mm256_movemask_epi8(table.misses::<false>(block)) as u32);
    let len = data.len();
    let (lo, hi) = if let (Some(first), Some(last)) =
        (data.first_chunk::<64>(), data.last_chunk::<64>())
        && len > 64
    {
        let head = bits(a) | (bits(&first.as_chunks::<32>().0[1]) << 32);
        let back = bits(&last.as_chunks::<32>().0[0]) | (bits(d) << 32);
        (head, back >> (128 - len))
    } else {
        (bits(a) | (bits(d) << (len - 32)), 0)
    };
    let Query::Find { outside, reverse } = q else {
        return (len as u64) - u64::from(lo.count_ones() + hi.count_ones());
    };
    let (first, last) = if outside {
        (lo, hi)
    } else if len > 64 {
        (!lo, !hi & (u64::MAX >> (128 - len)))
    } else {
        (!lo & (u64::MAX >> (64 - len)), 0)
    };
    if last != 0 && (reverse || first == 0) {
        64 + super::position::<1>(last, reverse)
    } else if first != 0 {
        super::position::<1>(first, reverse)
    } else {
        0
    }
}

#[target_feature(enable = "avx2")]
pub(super) fn run(q: Query, mask: &Mask, bytes: &[u8]) -> u64 {
    if bytes.len() <= 128 {
        return short(q, mask, bytes);
    }
    match q {
        Query::Count => counts([mask], bytes)[0],
        Query::Find { outside, reverse } => super::band::find(
            mask,
            bytes,
            reverse,
            |part| {
                if part.len() >= CHECK_BANK && one_bank(mask) {
                    search::<true>(mask, part, outside, reverse)
                } else {
                    search::<false>(mask, part, outside, reverse)
                }
            },
            |rule, part| locate(rule, part, outside, reverse),
        ),
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn search<const ASCII: bool>(mask: &Mask, bytes: &[u8], outside: bool, reverse: bool) -> u64 {
    let table = Tables::prepare::<ASCII>(mask);
    let flip = if ASCII && inverted(mask) { u64::MAX } else { 0 };
    super::find::<64, 1>(mask, bytes, outside, reverse, |block| {
        let halves = block.as_chunks::<32>().0;
        let lo = _mm256_movemask_epi8(table.misses::<ASCII>(&halves[0]));
        let hi = _mm256_movemask_epi8(table.misses::<ASCII>(&halves[1]));
        (u64::from(lo as u32) | (u64::from(hi as u32) << 32)) ^ flip
    })
}

#[inline]
#[target_feature(enable = "avx2")]
fn matches(block: &[u8; 32], rule: (__m256i, __m256i)) -> __m256i {
    // SAFETY: Each block contains 32 initialized bytes.
    let input = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
    _mm256_cmpeq_epi8(_mm256_and_si256(input, rule.0), rule.1)
}

// Translate unsigned [0,len) into signed [-128,len-128). With
// a single accepted value we can use equality instead.
#[derive(Clone, Copy)]
struct Interval {
    bits: __m256i,
    origin: __m256i,
    end: __m256i,
}
impl Interval {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn new(b: super::band::Band) -> Self {
        Self {
            bits: _mm256_set1_epi8(b.bits as i8),
            origin: _mm256_set1_epi8(b.start.wrapping_add(128) as i8),
            end: _mm256_set1_epi8(b.len.wrapping_add(128) as i8),
        }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn accepts(self, block: &[u8; 32]) -> __m256i {
        // SAFETY: Each block contains 32 initialized bytes.
        let input = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
        _mm256_cmpgt_epi8(
            self.end,
            _mm256_sub_epi8(_mm256_and_si256(input, self.bits), self.origin),
        )
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn locate(f: super::band::Band, bytes: &[u8], outside: bool, reverse: bool) -> Option<u64> {
    if f.len == 1 {
        let rule = (
            _mm256_set1_epi8(f.bits as i8),
            _mm256_set1_epi8(f.start as i8),
        );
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
#[target_feature(enable = "avx2")]
fn scan(
    bytes: &[u8],
    invert: bool,
    reverse: bool,
    select: impl Fn(&[u8; 32]) -> __m256i,
) -> Option<u64> {
    let flip = if invert { u32::MAX } else { 0 };
    super::band::wide::<128, 32, 1, _>(
        bytes,
        reverse,
        select,
        |a, b| {
            if invert {
                _mm256_and_si256(a, b)
            } else {
                _mm256_or_si256(a, b)
            }
        },
        |m| u64::from((_mm256_movemask_epi8(m) as u32) ^ flip),
    )
}

#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn counts<const N: usize>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    if bytes.len() >= super::field::MIN_BYTES
        && let Some(bands) = super::band::all(masks)
    {
        if bands.iter().all(|b| b.len == 1) {
            let rules = bands.map(|f| {
                (
                    _mm256_set1_epi8(f.bits as i8),
                    _mm256_set1_epi8(f.start as i8),
                )
            });
            return tally::<N>(
                bytes,
                |i, block| matches(block, rules[i]),
                |i| bands[i].inverted,
            );
        }
        if N == 1 && bands[0].bits == u8::MAX {
            let rule = Interval::new(super::band::Band {
                bits: u8::MAX,
                ..bands[0]
            });
            return tally::<N>(bytes, |_, block| rule.accepts(block), |_| bands[0].inverted);
        }
        let rules = bands.map(|b| Interval::new(b));
        return tally::<N>(
            bytes,
            |i, block| rules[i].accepts(block),
            |i| bands[i].inverted,
        );
    }
    // Called after short() or for groups of at least one full vector.
    debug_assert!(bytes.len() >= MIN_BYTES);
    // The upper table is unnecessary if every mask has a uniform high
    // half. For a single mixed mask, use both tables immediately.
    if (N > 1 || bytes.len() >= CHECK_BANK) && masks.iter().all(|m| one_bank(m)) {
        return parallel::<N, true>(masks, bytes);
    }
    if N == 1 {
        return parallel::<N, false>(masks, bytes);
    }

    // Share an exact high-bit test across the counts. Keep it local so a
    // single non-ASCII byte only affects the block containing that byte.
    let mut total = [0; 4];
    for part in bytes.chunks(8192) {
        if part.len() < MIN_BYTES {
            for (dst, m) in total.iter_mut().zip(masks) {
                *dst += Query::Count.scalar(m, part);
            }
            break;
        }
        let high = part.iter().fold(0_u8, |bits, b| bits | b);
        let counts = if high < 128 {
            parallel::<N, true>(masks, part)
        } else {
            parallel::<N, false>(masks, part)
        };
        for (dst, n) in total.iter_mut().zip(counts).take(N) {
            *dst += n;
        }
    }
    total
}

// Decode each input block once, then test each bitmap independently.
// Keep at most four tables in flight to limit register pressure.
#[inline]
#[target_feature(enable = "avx2")]
fn parallel<const N: usize, const ASCII: bool>(masks: [&Mask; N], bytes: &[u8]) -> [u64; 4] {
    let tables = masks.map(|m| Tables::prepare::<ASCII>(m));
    tally::<N>(
        bytes,
        |i, block| tables[i].misses::<ASCII>(block),
        |i| !(ASCII && inverted(masks[i])),
    )
}

#[inline]
#[target_feature(enable = "avx2")]
fn tally<const N: usize>(
    bytes: &[u8],
    select: impl Fn(usize, &[u8; 32]) -> __m256i,
    complement: impl Fn(usize) -> bool,
) -> [u64; 4] {
    let (blocks, tail) = bytes.as_chunks::<32>();
    let zero = _mm256_setzero_si256();
    let mut total = [zero; N];
    // Each selected byte contributes 0xff. Subtracting adds one to that
    // lane. Fold before an eighth bit can overflow.
    for part in blocks.chunks(255) {
        let mut lanes = [zero; N];
        for block in part {
            for (i, lane) in lanes.iter_mut().enumerate() {
                *lane = _mm256_sub_epi8(*lane, select(i, block));
            }
        }
        for i in 0..N {
            total[i] = _mm256_add_epi64(total[i], _mm256_sad_epu8(lanes[i], zero));
        }
    }
    let mut result = [0; 4];
    for i in 0..N {
        // SAFETY: Both types are 256 bits with no invalid bit patterns.
        let count: [u64; 4] = unsafe { core::mem::transmute(total[i]) };
        let mut count = count.into_iter().sum::<u64>();
        if !tail.is_empty()
            && let Some(last) = bytes.last_chunk::<32>()
        {
            // Only count lanes past the last full block. Low lanes in
            // this final, in-bounds load were already included above.
            let bits = _mm256_movemask_epi8(select(i, last)) as u32;
            count += u64::from((bits >> (32 - tail.len())).count_ones());
        }
        result[i] = if complement(i) {
            bytes.len() as u64 - count
        } else {
            count
        };
    }
    result
}
