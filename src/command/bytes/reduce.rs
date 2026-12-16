//! Exact integer reductions shared by the CLI, freestanding ABI and Node adapter.
//! Callers limit the slice to u32::MAX bytes, so a sum fits in 40 bits.

#[path = "range.rs"]
mod range;
pub(crate) use range::Search;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Sum,
    Xor,
    Or,
    And,
    Count(u8),
    Min,
    Max,
    Search(Search),
}

impl TryFrom<(u32, u32)> for Op {
    type Error = ();
    fn try_from((code, arg): (u32, u32)) -> Result<Self, Self::Error> {
        Ok(match (code, arg) {
            (0, 0) => Self::Sum,
            (1, 0) => Self::Xor,
            (2, 0) => Self::Or,
            (3, 0) => Self::And,
            (4, byte) => Self::Count(u8::try_from(byte).map_err(|_| ())?),
            (5, 0) => Self::Min,
            (6, 0) => Self::Max,
            (16..=19, arg) => Self::Search(Search::decode(code, arg)?),
            _ => return Err(()),
        })
    }
}

impl Op {
    pub(crate) fn run(self, bytes: &[u8]) -> u64 {
        // Handle immediate matches and constant predicates before CPU dispatch.
        if let Op::Search(search) = self
            && let Some(result) = search.shortcut(bytes)
        {
            return result;
        }
        #[cfg(target_arch = "x86_64")]
        if bytes.len() >= 256 && super::cpu::packed(bytes.len()) {
            // SAFETY: Host and OS support for AVX2 were checked above.
            return unsafe { wide(self, bytes) };
        }
        run(self, bytes)
    }
}

#[inline(always)]
fn run(op: Op, bytes: &[u8]) -> u64 {
    let values = bytes.iter().copied();
    u64::from(match op {
        Op::Search(search) => return search.run(bytes),
        Op::Sum => return accumulate(bytes, None),
        Op::Count(byte) => return accumulate(bytes, Some(byte)),
        Op::Xor => values.fold(0, core::ops::BitXor::bitxor),
        Op::Or => bounded::<255>(bytes, 0, core::ops::BitOr::bitor),
        Op::And => bounded::<0>(bytes, 255, core::ops::BitAnd::bitand),
        Op::Min => bounded::<0>(bytes, 255, u8::min),
        Op::Max => bounded::<255>(bytes, 0, u8::max),
    })
}

// MIN, MAX, AND and OR have a final value that no suffix can change.
// Check a short prefix, then amortize each decision over a vectorizable run.
#[inline(always)]
fn bounded<const STOP: u8>(bytes: &[u8], initial: u8, pair: impl Fn(u8, u8) -> u8 + Copy) -> u8 {
    let apply = |s: &[u8]| s.iter().copied().fold(initial, pair);
    let Some((head, rest)) = bytes.split_first_chunk::<256>() else {
        return apply(bytes);
    };
    let mut result = apply(head);
    for block in rest.chunks(8192) {
        if result == STOP {
            break;
        }
        result = pair(result, apply(block));
    }
    result
}

#[inline(always)]
fn scalar(bytes: &[u8], byte: Option<u8>) -> u64 {
    match byte {
        Some(value) => bytes.iter().filter(|&&b| b == value).count() as u64,
        None => bytes.iter().map(|&v| u64::from(v)).sum(),
    }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn accumulate(bytes: &[u8], byte: Option<u8>) -> u64 {
    // SAFETY: NEON is enabled for this build.
    unsafe { neon(bytes, byte) }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
fn neon(bytes: &[u8], byte: Option<u8>) -> u64 {
    use core::arch::aarch64::*;
    let (blocks, tail) = bytes.as_chunks::<64>();
    let load = |b: &[u8; 16]| {
        // SAFETY: NEON is enabled for this build. Each unaligned load
        // covers one complete 16-byte group within the slice.
        unsafe { vld1q_u8(b.as_ptr()) }
    };
    let mut total = scalar(tail, byte);
    if let Some(b) = byte {
        let target = vdupq_n_u8(b);
        // Every match adds one. Each byte lane sees at most 255 inputs.
        for group in blocks.chunks(255) {
            let mut sums = [vdupq_n_u8(0); 4];
            for block in group {
                for (sum, lane) in sums.iter_mut().zip(block.as_chunks::<16>().0) {
                    *sum = vsubq_u8(*sum, vceqq_u8(load(lane), target));
                }
            }
            for sum in sums {
                total += u64::from(vaddlvq_u8(sum))
            }
        }
    } else {
        // Two bytes per 16-bit lane. 128 * 2 * 255 = 65,280.
        for group in blocks.chunks(128) {
            let mut sums = [vdupq_n_u16(0); 4];
            for block in group {
                for (sum, lane) in sums.iter_mut().zip(block.as_chunks::<16>().0) {
                    *sum = vpadalq_u8(*sum, load(lane));
                }
            }
            for sum in sums {
                total += u64::from(vaddlvq_u16(sum))
            }
        }
    }
    total
}

#[cfg(not(any(
    target_arch = "x86_64",
    target_arch = "wasm32",
    all(target_arch = "aarch64", target_feature = "neon")
)))]
#[inline(always)]
fn accumulate(bytes: &[u8], byte: Option<u8>) -> u64 {
    scalar(bytes, byte)
}

// SAD against zero sums eight unsigned bytes per 64-bit lane. For a count,
// each matching lane contributes one and all other bytes contribute zero.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn accumulate(bytes: &[u8], byte: Option<u8>) -> u64 {
    use core::arch::x86_64::*;
    let (chunks, tail) = bytes.as_chunks::<16>();
    // SAFETY: SSE2 is a baseline x86-64 feature. Each unaligned load spans
    // exactly one complete 16-byte chunk. No padding or alignment is needed.
    unsafe {
        let zero = _mm_setzero_si128();
        let mut acc = zero;
        for chunk in chunks {
            let v = _mm_loadu_si128(chunk.as_ptr().cast());
            let terms = match byte {
                Some(x) => {
                    _mm_and_si128(_mm_cmpeq_epi8(v, _mm_set1_epi8(x as i8)), _mm_set1_epi8(1))
                }
                None => v,
            };
            acc = _mm_add_epi64(acc, _mm_sad_epu8(terms, zero));
        }
        let lanes: [u64; 2] = core::mem::transmute(acc);
        lanes[0] + lanes[1] + scalar(tail, byte)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn wide(op: Op, bytes: &[u8]) -> u64 {
    use core::arch::x86_64::*;
    if let Op::Search(search) = op {
        // SAFETY: This function already requires AVX2.
        return unsafe { search.wide(bytes) };
    }
    if let Op::Count(byte) = op {
        // SAFETY: This function already requires AVX2.
        return unsafe { count_avx(bytes, byte) };
    }
    if op != Op::Sum {
        return run(op, bytes);
    }
    let (chunks, tail) = bytes.as_chunks::<32>();
    let zero = _mm256_setzero_si256();
    let mut acc = zero;
    for chunk in chunks {
        // SAFETY: Every chunk covers exactly 32 bytes, with no alignment requirement.
        let v = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
        acc = _mm256_add_epi64(acc, _mm256_sad_epu8(v, zero));
    }
    // SAFETY: Both types are 256 bits and every bit pattern is a valid lane.
    let lanes: [u64; 4] = unsafe { core::mem::transmute(acc) };
    lanes.into_iter().sum::<u64>() + scalar(tail, None)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn count_avx(bytes: &[u8], byte: u8) -> u64 {
    use core::arch::x86_64::*;
    let (stripes, tail) = bytes.as_chunks::<64>();
    let target = _mm256_set1_epi8(byte as i8);
    let zero = _mm256_setzero_si256();
    let mut sum = zero;
    // A match is 0xff. Subtracting adds one in that byte lane. Fold
    // into wide totals after at most 255 contributions per lane.
    for batch in stripes.chunks(255) {
        let mut counters = [zero; 2];
        for stripe in batch {
            for (counter, data) in counters.iter_mut().zip(stripe.as_chunks::<32>().0) {
                // SAFETY: Each half-stripe is a full unaligned 32-byte range.
                let v = unsafe { _mm256_loadu_si256(data.as_ptr().cast()) };
                *counter = _mm256_sub_epi8(*counter, _mm256_cmpeq_epi8(v, target));
            }
        }
        for each in counters {
            sum = _mm256_add_epi64(sum, _mm256_sad_epu8(each, zero));
        }
    }
    // SAFETY: Both types are 256 bits and every bit pattern is a valid lane.
    let lanes: [u64; 4] = unsafe { core::mem::transmute(sum) };
    lanes.into_iter().sum::<u64>() + accumulate(tail, Some(byte))
}

#[cfg(target_arch = "wasm32")]
fn accumulate(bytes: &[u8], byte: Option<u8>) -> u64 {
    use core::arch::wasm32::*;
    // The adapter bounds each invocation to one 64 KiB section. Independent
    // 32-bit lane sums cannot overflow even if every byte is 255.
    let (chunks, tail) = bytes.as_chunks::<16>();
    let mut acc = u32x4_splat(0);
    for chunk in chunks {
        // SAFETY: v128_load accepts an unaligned 16-byte range.
        let v = unsafe { v128_load(chunk.as_ptr().cast()) };
        let terms = match byte {
            Some(x) => v128_and(u8x16_eq(v, u8x16_splat(x)), u8x16_splat(1)),
            None => v,
        };
        let pairs = u16x8_extadd_pairwise_u8x16(terms);
        acc = u32x4_add(acc, u32x4_extadd_pairwise_u16x8(pairs));
    }
    let sum = u32x4_extract_lane::<0>(acc)
        + u32x4_extract_lane::<1>(acc)
        + u32x4_extract_lane::<2>(acc)
        + u32x4_extract_lane::<3>(acc);
    u64::from(sum) + scalar(tail, byte)
}

#[cfg(test)]
#[path = "range_tests.rs"]
mod range_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_only_complete_prefixes_and_keep_late_extremes() {
        use core::cell::Cell;
        let mut data = vec![0x34; 65539];
        data[0] = 0x57;
        for offset in [255, 256, 257, 8191, 8448, 12641, 65537] {
            data[offset] = 0;
            data[offset + 1] = 255;
            for n in [offset, offset + 1, offset + 2, data.len()] {
                let v = &data[..n];
                assert_eq!(Op::Min.run(v), if n > offset { 0 } else { 0x34 });
                assert_eq!(Op::Max.run(v), if n > offset + 1 { 255 } else { 0x57 });
                assert_eq!(Op::And.run(v), if n > offset { 0 } else { 0x14 });
                assert_eq!(Op::Or.run(v), if n > offset + 1 { 255 } else { 0x77 });
            }
            data[offset..=offset + 1].fill(0x34);
        }
        let visited = Cell::new(0);
        data[0] = 0;
        let min = bounded::<0>(&data, 255, |a, b| {
            visited.set(visited.get() + 1);
            a.min(b)
        });
        assert_eq!(min, 0);
        assert!(visited.get() < data.len());
    }

    #[test]
    fn sums_and_counts_match_scalar_code_with_unaligned_and_saturated_input() {
        let mixed: Vec<_> = (0..=u8::MAX).cycle().take((1 << 16) + 77).collect();
        let same = vec![255; mixed.len()];
        for input in [&mixed, &same] {
            for n in (0..129).chain([
                255, 256, 511, 4095, 4096, 4097, 16319, 16320, 16321, 16384, 32640, 32768, 65535,
                65536, 65537,
            ]) {
                let data = &input[13..13 + n];
                assert_eq!(
                    Op::Sum.run(data),
                    data.iter().map(|&x| u64::from(x)).sum::<u64>()
                );
                for byte in [0, 13, 255] {
                    assert_eq!(
                        Op::Count(byte).run(data),
                        data.iter().filter(|&&b| b == byte).count() as u64
                    );
                }
            }
        }
    }
}
