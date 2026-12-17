//! Keep a mask of the next separators instead of restarting the scanner
//! after every short key. Always report offsets in source order.
pub(super) struct Ends<'a> {
    rest: &'a [u8],
    delimiter: u8,
    base: usize,
    mask: u64,
}

impl<'a> Ends<'a> {
    #[inline]
    pub(super) fn new(delimiter: u8, data: &'a [u8]) -> Self {
        Self {
            rest: data,
            delimiter,
            base: 0,
            mask: 0,
        }
    }
}

impl Iterator for Ends<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        while self.mask == 0 {
            let Some((head, tail)) = self.rest.split_first_chunk::<64>() else {
                let p = memchr::memchr(self.delimiter, self.rest)?;
                self.rest = &self.rest[p + 1..];
                self.base += p + 1;
                return Some(self.base - 1);
            };
            self.mask = matches(head, self.delimiter);
            self.base += head.len();
            self.rest = tail;
        }
        let bit = self.mask.trailing_zeros();
        self.mask &= self.mask - 1;
        Some(self.base - 64 + bit as usize)
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[inline]
fn matches(data: &[u8; 64], delimiter: u8) -> u64 {
    use std::arch::x86_64::*;
    // SAFETY: Each unaligned load covers a disjoint 16-byte part of this
    // 64-byte block and SSE2 is a compile-time requirement of this path.
    unsafe {
        let d = _mm_set1_epi8(delimiter as i8);
        let chunk = |i| {
            let x = _mm_loadu_si128(data.as_ptr().add(i).cast());
            _mm_movemask_epi8(_mm_cmpeq_epi8(x, d)) as u64
        };
        chunk(0) | (chunk(16) << 16) | (chunk(32) << 32) | (chunk(48) << 48)
    }
}

#[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
#[inline]
fn matches(data: &[u8; 64], delimiter: u8) -> u64 {
    let repeated = u64::from_ne_bytes([delimiter; 8]);
    let mask = 0x7f7f_7f7f_7f7f_7f7f;
    // Isolate exact zero bytes without borrowing between lanes, then
    // gather the eight high bits in ascending address order.
    let mut keys = 0;
    for (n, x) in data.as_chunks::<8>().0.iter().enumerate() {
        let z = u64::from_le_bytes(*x) ^ repeated;
        let found = !(z | ((z & mask) + mask)) & !mask;
        keys |= (found.wrapping_mul(0x0002_0408_1020_4081) >> 56) << (8 * n);
    }
    keys
}

#[test]
fn every_separator_including_unaligned_tails_matches_the_independent_scan() {
    for sep in [0u8, b'\n', 255] {
        let mut bytes = vec![sep; 512];
        for (i, b) in bytes.iter_mut().enumerate() {
            if i & 0x40 != 0 || i % 23 < 7 {
                *b = sep.wrapping_add(i as u8);
            }
        }
        for start in 0..64 {
            for n in [
                0, 1, 7, 8, 15, 16, 31, 32, 63, 64, 65, 123, 128, 129, 197, 389,
            ] {
                let input = &bytes[start..start + n];
                assert!(Ends::new(sep, input).eq(memchr::memchr_iter(sep, input)));
            }
        }
    }
    for i in 0..64 {
        let mut bytes = [1u8; 64];
        bytes[i] = 0;
        assert_eq!(matches(&bytes, 0), 1 << i);
        assert_eq!(matches(&bytes, 1), !(1 << i));
    }
}
