//! Return a one-based position, or zero when no byte matches. All byte
//! arithmetic below is modulo 256, including for intervals that touch 255.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Search {
    lo: u8,
    len: u16,
    pub(crate) reverse: bool,
}

impl Search {
    pub(super) fn decode(code: u32, arg: u32) -> Result<Self, ()> {
        let [lo, hi] = u16::try_from(arg).map_err(|_| ())?.to_be_bytes();
        // With wrapping subtraction, the complement is also an interval.
        // Use u16 to distinguish no match from the entire byte domain.
        let len = u16::from(hi.checked_sub(lo).ok_or(())?) + 1;
        let (lo, len) = if code & 1 == 0 {
            (lo, len)
        } else {
            (hi.wrapping_add(1), 256 - len)
        };
        Ok(Self {
            lo,
            len,
            reverse: code & 2 != 0,
        })
    }

    // The byte interval [min, max] maps to consecutive wrapping distances.
    // Once the first is outside, the only way back in is through zero.
    pub(crate) fn excludes(self, min: u8, max: u8) -> bool {
        let start = u16::from(min.wrapping_sub(self.lo));
        self.len == 0 || (start >= self.len && start + u16::from(max - min) < 256)
    }

    pub(crate) fn predicate(self) -> (u8, u16) {
        (self.lo, self.len)
    }

    pub(crate) fn matches(self, b: u8) -> bool {
        u16::from(b.wrapping_sub(self.lo)) < self.len
    }

    // Before vector setup, handle an immediate hit and both constant
    // predicates. On a nonempty remaining input len is now 1..=255.
    pub(super) fn shortcut(self, bytes: &[u8]) -> Option<u64> {
        let start = if self.reverse {
            bytes.last()
        } else {
            bytes.first()
        };
        let &b = start?;
        if self.matches(b) {
            Some(if self.reverse { bytes.len() as u64 } else { 1 })
        } else if self.len == 0 {
            Some(0)
        } else {
            None
        }
    }

    fn scalar(self, bytes: &[u8]) -> Option<usize> {
        let matches = |&v: &u8| self.matches(v);
        if self.reverse {
            bytes.iter().rposition(matches)
        } else {
            bytes.iter().position(matches)
        }
    }

    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    pub(super) fn run(self, bytes: &[u8]) -> u64 {
        // SAFETY: NEON is enabled for this build.
        unsafe { self.neon(bytes) }
    }

    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    #[target_feature(enable = "neon")]
    fn neon(self, bytes: &[u8]) -> u64 {
        use core::arch::aarch64::*;
        let low = vdupq_n_u8(self.lo);
        let rest = self.skip(bytes, |block| {
            let v = block.as_chunks::<16>().0;
            let dist = |i: usize| {
                // SAFETY: NEON is enabled and each block has eight full lanes.
                let current = unsafe { vld1q_u8(v[i].as_ptr()) };
                vsubq_u8(current, low)
            };
            let min4 = |i| {
                vminq_u8(
                    vminq_u8(dist(i), dist(i + 1)),
                    vminq_u8(dist(i + 2), dist(i + 3)),
                )
            };
            u16::from(vminvq_u8(vminq_u8(min4(0), min4(4)))) >= self.len
        });
        let offset = if self.reverse {
            0
        } else {
            bytes.len() - rest.len()
        };
        self.scalar(rest).map_or(0, |i| (offset + i + 1) as u64)
    }

    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "wasm32",
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    pub(super) fn run(self, bytes: &[u8]) -> u64 {
        self.scalar(bytes).map_or(0, |i| i as u64 + 1)
    }

    // The mask's least significant bit is the first byte in memory.
    // Work from the requested end, so the first decision always covers
    // a whole vector if one is available. The remainder is at the far end.
    #[cfg(any(target_arch = "x86_64", target_arch = "wasm32"))]
    #[inline(always)]
    fn scan<const N: usize>(self, mut bytes: &[u8], mask: impl Fn(&[u8; N]) -> u32) -> u64 {
        let mut offset = 0;
        if self.reverse {
            while let Some((rest, block)) = bytes.split_last_chunk::<N>() {
                let hits = mask(block);
                if hits != 0 {
                    return rest.len() as u64 + u64::from(32 - hits.leading_zeros());
                }
                bytes = rest;
            }
        } else {
            while let Some((block, rest)) = bytes.split_first_chunk::<N>() {
                let hits = mask(block);
                if hits != 0 {
                    return offset + u64::from(hits.trailing_zeros()) + 1;
                }
                bytes = rest;
                offset += N as u64;
            }
        }
        self.scalar(bytes).map_or(0, |i| offset + i as u64 + 1)
    }

    // SSE2 compares signed lanes. Bias the wrapping distance and the
    // exclusive limit by 128 to compare them as unsigned bytes.
    #[cfg(target_arch = "x86_64")]
    pub(super) fn run(self, bytes: &[u8]) -> u64 {
        use core::arch::x86_64::*;
        // SAFETY: SSE2 is a baseline x86-64 feature. The unaligned load
        // covers exactly one complete 16-byte block.
        unsafe {
            let shift = _mm_set1_epi8(128u8.wrapping_sub(self.lo) as i8);
            let limit = _mm_set1_epi8((self.len as u8 ^ 128) as i8);
            self.scan::<16>(bytes, |block| {
                let x = _mm_loadu_si128(block.as_ptr().cast());
                let hits = _mm_cmpgt_epi8(limit, _mm_add_epi8(x, shift));
                _mm_movemask_epi8(hits) as u32
            })
        }
    }

    // Most validation scans miss. Reject four vectors with one mask and
    // resolve their exact offset only when at least one lane matched.
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_feature = "neon")
    ))]
    #[inline(always)]
    fn skip(self, bytes: &[u8], misses: impl Fn(&[u8; 128]) -> bool) -> &[u8] {
        let mut rest = bytes;
        if self.reverse {
            while let Some((next, block)) = rest.split_last_chunk::<128>() {
                if !misses(block) {
                    break;
                }
                rest = next;
            }
        } else {
            while let Some((block, next)) = rest.split_first_chunk::<128>() {
                if !misses(block) {
                    break;
                }
                rest = next;
            }
        }
        rest
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn wide(self, bytes: &[u8]) -> u64 {
        use core::arch::x86_64::*;
        // SAFETY: Each input is a complete, possibly unaligned 32-byte block.
        let load = |b: &[u8; 32]| unsafe { _mm256_loadu_si256(b.as_ptr().cast()) };
        let shift = _mm256_set1_epi8(128u8.wrapping_sub(self.lo) as i8);
        let limit = _mm256_set1_epi8((self.len as u8 ^ 128) as i8);
        let biased = |b: &[u8; 32]| _mm256_add_epi8(load(b), shift);
        let mask = |x| _mm256_movemask_epi8(_mm256_cmpgt_epi8(limit, x)) as u32;
        // A lane below the limit in any vector survives in the minimum.
        let rest = self.skip(bytes, |block| {
            let v = block.as_chunks::<32>().0;
            let a = _mm256_min_epi8(biased(&v[0]), biased(&v[1]));
            let b = _mm256_min_epi8(biased(&v[2]), biased(&v[3]));
            mask(_mm256_min_epi8(a, b)) == 0
        });
        let offset = if self.reverse {
            0
        } else {
            bytes.len() - rest.len()
        };
        let local = self.scan::<32>(rest, |block| mask(biased(block)));
        if local == 0 { 0 } else { offset as u64 + local }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn run(self, bytes: &[u8]) -> u64 {
        use core::arch::wasm32::*;
        let lo = u8x16_splat(self.lo);
        let limit = u8x16_splat(self.len as u8);
        self.scan::<16>(bytes, |block| {
            // SAFETY: v128_load accepts an unaligned 16-byte range.
            let x = unsafe { v128_load(block.as_ptr().cast()) };
            u32::from(u8x16_bitmask(u8x16_lt(u8x16_sub(x, lo), limit)))
        })
    }
}
