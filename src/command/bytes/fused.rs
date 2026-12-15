//! Share AVX2 loads across reductions. Searches are handled separately so a
//! match at either end still takes constant work.
use super::{Check, MAX_CHECKS, Op};
use core::arch::x86_64::*;

#[derive(Default)]
struct Summary {
    keys: [u8; MAX_CHECKS],
    counts: [u32; MAX_CHECKS],
    used: usize,
    pair: Option<(u64, u8)>,
    bounds: Option<[u8; 4]>,
}

impl Summary {
    fn value(&self, op: Op) -> Option<u64> {
        match op {
            Op::Sum => Some(self.pair?.0),
            Op::Xor => Some(u64::from(self.pair?.1)),
            Op::Or => Some(u64::from(self.bounds?[0])),
            Op::And => Some(u64::from(self.bounds?[1])),
            Op::Min => Some(u64::from(self.bounds?[2])),
            Op::Max => Some(u64::from(self.bounds?[3])),
            Op::Count(byte) => self
                .keys
                .iter()
                .zip(&self.counts)
                .take(self.used)
                .find_map(|(&k, &n)| (k == byte).then_some(u64::from(n))),
            Op::Search(_) => None,
        }
    }

    fn add(&mut self, byte: u8) {
        if !self.keys.iter().take(self.used).any(|&b| b == byte)
            && let Some(slot) = self.keys.get_mut(self.used)
        {
            *slot = byte;
            self.used += 1;
        }
    }
}

// A count already settles a missing singleton. For other ranges, avoid
// computing extrema solely for a match close to the requested end.
fn distant_range(checks: &[Check], data: &[u8]) -> bool {
    checks.iter().any(|check| {
        let Op::Search(search) = check.op else {
            return false;
        };
        if check.finished() || search.predicate().1 <= 1 {
            return false;
        }
        let edge = if search.reverse {
            data.last_chunk::<256>()
        } else {
            data.first_chunk::<256>()
        };
        edge.is_some_and(|s| check.op.run(s) == 0)
    })
}

pub(super) unsafe fn extend(checks: &mut [Check], data: &[u8], offset: usize) {
    let mut result = Summary::default();
    let mut pairs = 0;
    let mut counts = 0;
    let mut bounds = 0;
    let mut searches = 0;
    for check in checks.iter_mut() {
        match check.op {
            Op::Sum | Op::Xor => pairs += 1,
            Op::Count(byte) => {
                result.add(byte);
                counts += 1;
            }
            Op::Search(_) => searches += usize::from(!check.finished()),
            _ if !check.finished() => {
                // These four folds are idempotent. Inspecting a short prefix
                // twice cannot change their value. Avoid adding full scans
                // when a prefix already fixes the answer.
                if let Some(head) = data.first_chunk::<2048>() {
                    check.accept(check.op.run(head), offset);
                }
                bounds += usize::from(!check.finished());
            }
            _ => {}
        }
    }
    let full = pairs + counts;
    let mut start = 0;
    // SAFETY: Hardware and OS support for AVX2 are checked by the caller.
    unsafe {
        if full == 0 && bounds >= 2 {
            scan::<0, true, false>(data, &mut result, 0);
        } else if pairs == 0 && counts == 1 && searches >= 2 && distant_range(checks, data) {
            scan::<1, true, false>(data, &mut result, 0);
            start = 1;
        } else if full > 0 && full + bounds >= 3 && bounds > 0 {
            if result.used <= 1 {
                scan::<1, true, true>(data, &mut result, 0);
                start = 1;
            } else {
                scan::<2, true, true>(data, &mut result, 0);
                start = 2;
            }
        } else if pairs > 0 && full >= 2 {
            match result.used {
                0 => scan::<0, false, true>(data, &mut result, 0),
                1 => scan::<1, false, true>(data, &mut result, 0),
                _ => scan::<2, false, true>(data, &mut result, 0),
            }
            start = 2;
        }
        // Six target/counter pairs fit in registers beside the input.
        while start < result.used {
            match result.used - start {
                1 => {
                    // A final single count has its own unrolled kernel.
                    if let Some((&key, slot)) =
                        result.keys.get(start).zip(result.counts.get_mut(start))
                    {
                        *slot = Op::Count(key).run(data) as u32;
                    }
                }
                2 => scan::<2, false, false>(data, &mut result, start),
                3..=4 => scan::<4, false, false>(data, &mut result, start),
                _ => scan::<6, false, false>(data, &mut result, start),
            }
            start += 6;
        }
    }
    let mut known = super::Domain::ALL;
    if let Some([_, _, low, high]) = result.bounds {
        known.low = low;
        known.high = high;
    }
    super::aggregate(checks, data, offset, known, |op| {
        result.value(op).unwrap_or_else(|| op.run(data))
    });
}

#[target_feature(enable = "avx2")]
unsafe fn scan<const N: usize, const BOUNDS: bool, const PAIR: bool>(
    data: &[u8],
    out: &mut Summary,
    start: usize,
) {
    let (stripes, tail) = data.as_chunks::<32>();
    let zero = _mm256_setzero_si256();
    let ones = _mm256_set1_epi8(-1);
    let mut keys = [zero; N];
    for (key, &b) in keys.iter_mut().zip(out.keys.iter().skip(start)) {
        *key = _mm256_set1_epi8(b as i8);
    }
    let mut totals = [zero; N];
    let (mut sum, mut xor, mut or, mut and, mut min, mut max) =
        (zero, zero, zero, ones, ones, zero);
    for group in stripes.chunks(255) {
        let mut counters = [zero; N];
        for stripe in group {
            // SAFETY: Each stripe is exactly one readable, possibly unaligned vector.
            let v = unsafe { _mm256_loadu_si256(stripe.as_ptr().cast()) };
            if PAIR {
                sum = _mm256_add_epi64(sum, _mm256_sad_epu8(v, zero));
                xor = _mm256_xor_si256(xor, v);
            }
            if BOUNDS {
                or = _mm256_or_si256(or, v);
                and = _mm256_and_si256(and, v);
                min = _mm256_min_epu8(min, v);
                max = _mm256_max_epu8(max, v);
            }
            for (counter, key) in counters.iter_mut().zip(keys.iter()) {
                *counter = _mm256_sub_epi8(*counter, _mm256_cmpeq_epi8(v, *key));
            }
        }
        // With extrema alone, both endpoints settle all four reductions.
        // Look only once per group. No unexamined suffix can change a result.
        if BOUNDS
            && !PAIR
            && N == 0
            && _mm256_movemask_epi8(_mm256_cmpeq_epi8(min, zero)) != 0
            && _mm256_movemask_epi8(_mm256_cmpeq_epi8(max, ones)) != 0
        {
            out.bounds = Some([255, 0, 0, 255]);
            return;
        }
        // Each byte holds at most 255 matches. Widen before the next group.
        for (total, counter) in totals.iter_mut().zip(counters) {
            *total = _mm256_add_epi64(*total, _mm256_sad_epu8(counter, zero));
        }
    }

    for ((slot, &key), total) in out.counts.iter_mut().zip(&out.keys).skip(start).zip(totals) {
        // Each counter is bounded by the input length, at most u32::MAX.
        *slot = (lanes(total) + Op::Count(key).run(tail)) as u32;
    }
    if PAIR {
        out.pair = Some((
            lanes(sum) + Op::Sum.run(tail),
            bytes(xor).fold(0, core::ops::BitXor::bitxor) ^ Op::Xor.run(tail) as u8,
        ));
    }
    if BOUNDS {
        out.bounds = Some([
            bytes(or).fold(0, core::ops::BitOr::bitor) | Op::Or.run(tail) as u8,
            bytes(and).fold(255, core::ops::BitAnd::bitand) & Op::And.run(tail) as u8,
            bytes(min).fold(Op::Min.run(tail) as u8, u8::min),
            bytes(max).fold(Op::Max.run(tail) as u8, u8::max),
        ]);
    }
}

#[inline(always)]
fn lanes(v: __m256i) -> u64 {
    // SAFETY: Equal sizes and all bit patterns are valid.
    let a: [u64; 4] = unsafe { core::mem::transmute(v) };
    a.into_iter().sum()
}

#[inline(always)]
fn bytes(v: __m256i) -> impl Iterator<Item = u8> {
    // SAFETY: Equal sizes and all bit patterns are valid.
    let a: [u8; 32] = unsafe { core::mem::transmute(v) };
    a.into_iter()
}
