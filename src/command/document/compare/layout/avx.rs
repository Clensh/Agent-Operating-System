use super::{HIGH, LOW, Marks, routes::expand};
use core::arch::x86_64::*;

#[inline]
#[target_feature(enable = "avx2")]
fn bits(lo: __m256i, hi: __m256i) -> u64 {
    u64::from(_mm256_movemask_epi8(lo) as u32) | (u64::from(_mm256_movemask_epi8(hi) as u32) << 32)
}

#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn classify(block: &[u8; 64]) -> Marks {
    // SAFETY: Both tables have 16 bytes. The two 32-byte loads exactly
    // cover the block. The pointer alignment is immaterial.
    let low = _mm256_broadcastsi128_si256(unsafe { _mm_loadu_si128(LOW.as_ptr().cast()) });
    let high = _mm256_broadcastsi128_si256(unsafe { _mm_loadu_si128(HIGH.as_ptr().cast()) });
    let [a, b] =
        std::array::from_fn(|i| unsafe { _mm256_loadu_si256(block[i * 32..].as_ptr().cast()) });
    let [x, y] = [a, b].map(|v| {
        _mm256_and_si256(
            _mm256_shuffle_epi8(low, v),
            _mm256_shuffle_epi8(
                high,
                _mm256_and_si256(_mm256_srli_epi16::<4>(v), _mm256_set1_epi8(15)),
            ),
        )
    });
    let eq = |n| {
        bits(
            _mm256_cmpeq_epi8(a, _mm256_set1_epi8(n)),
            _mm256_cmpeq_epi8(b, _mm256_set1_epi8(n)),
        )
    };
    let test = |mask| {
        let missing = |v| {
            _mm256_cmpeq_epi8(
                _mm256_and_si256(v, _mm256_set1_epi8(mask)),
                _mm256_setzero_si256(),
            )
        };
        !bits(missing(x), missing(y))
    };
    Marks {
        quotes: eq(b'"' as i8),
        slashes: eq(b'\\' as i8),
        spaces: test(3),
        punctuation: test(28),
    }
}

#[inline]
#[target_feature(enable = "avx2,popcnt")]
pub(super) fn equal(block: &[u8; 64], source: &[u8; 64], skip: u64) -> bool {
    let mut at = 0;
    let [a, b] = std::array::from_fn(|i| {
        let mask = (skip >> (32 * i)) as u32;
        let (w, x) = expand(mask as u16);
        let (y, z) = expand((mask >> 16) as u16);
        let shuffle = _mm256_set_epi64x(z as i64, y as i64, x as i64, w as i64);
        // SAFETY: Each step advances at most 16 bytes. The two wide loads
        // exactly cover the block. No load assumes alignment or padding.
        let raw = unsafe { _mm256_loadu_si256(block[i * 32..].as_ptr().cast()) };
        let lo = unsafe { _mm_loadu_si128(source[at..].as_ptr().cast()) };
        at += (mask as u16).count_zeros() as usize;
        let hi = unsafe { _mm_loadu_si128(source[at..].as_ptr().cast()) };
        at += ((mask >> 16) as u16).count_zeros() as usize;
        let expanded = _mm256_shuffle_epi8(_mm256_set_m128i(hi, lo), shuffle);
        _mm256_cmpeq_epi8(raw, expanded)
    });
    bits(a, b) | skip == u64::MAX
}

#[inline]
#[target_feature(enable = "avx2,popcnt")]
pub(super) fn pack(block: &[u8; 64], out: &mut [u8; 64], mut skip: u64) {
    let mut at = 0;
    for chunk in block.as_chunks::<32>().0 {
        let mask = skip as u32;
        let (w, x) = super::routes::packed(mask as u16);
        let (y, z) = super::routes::packed((mask >> 16) as u16);
        let control = _mm256_set_epi64x(z as i64, y as i64, x as i64, w as i64);
        // SAFETY: Each block contains 32 readable bytes. Each store
        // advances at most eight bytes. No alignment assumptions.
        let raw = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
        let packed = _mm256_shuffle_epi8(raw, control);
        let a = _mm256_castsi256_si128(packed);
        let b = _mm256_extracti128_si256::<1>(packed);
        for (m, v) in mask.to_le_bytes().into_iter().zip([
            a,
            _mm_srli_si128::<8>(a),
            b,
            _mm_srli_si128::<8>(b),
        ]) {
            unsafe { _mm_storel_epi64(out[at..].as_mut_ptr().cast(), v) };
            at += m.count_zeros() as usize;
        }
        skip >>= 32;
    }
}

// Carryless multiplication by all ones computes every prefix XOR.
#[inline]
#[target_feature(enable = "pclmulqdq")]
pub(super) fn parity(bits: u64) -> u64 {
    _mm_cvtsi128_si64(_mm_clmulepi64_si128::<0>(
        _mm_cvtsi64_si128(bits as i64),
        _mm_set1_epi8(-1),
    )) as u64
}

#[inline]
pub(super) fn available() -> bool {
    is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("popcnt")
        && is_x86_feature_detected!("pclmulqdq")
}
