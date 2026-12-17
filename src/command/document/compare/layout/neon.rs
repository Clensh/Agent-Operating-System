use super::{HIGH, LOW, Marks, routes::expand};
use core::arch::aarch64::*;

#[inline]
#[target_feature(enable = "neon")]
fn masks(a: [uint8x16_t; 4]) -> u64 {
    // SAFETY: The weights have exactly 16 elements.
    let bits =
        unsafe { vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr()) };
    let [x, y, z, t] = a.map(|b| vandq_u8(b, bits));
    let pairs = vpaddq_u8(vpaddq_u8(x, y), vpaddq_u8(z, t));
    vget_lane_u64::<0>(vreinterpret_u64_u8(vpadd_u8(
        vget_low_u8(pairs),
        vget_high_u8(pairs),
    )))
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn classify(block: &[u8; 64]) -> Marks {
    // SAFETY: All input loads are taken from complete 16-byte arrays.
    let (low, high) = unsafe { (vld1q_u8(LOW.as_ptr()), vld1q_u8(HIGH.as_ptr())) };
    let bytes = std::array::from_fn(|i| unsafe { vld1q_u8(block[i * 16..].as_ptr()) });
    let tags = bytes.map(|v| {
        vandq_u8(
            vqtbl1q_u8(low, vandq_u8(v, vdupq_n_u8(15))),
            vqtbl1q_u8(high, vshrq_n_u8::<4>(v)),
        )
    });
    Marks {
        quotes: masks(bytes.map(|v| vceqq_u8(v, vdupq_n_u8(b'"')))),
        slashes: masks(bytes.map(|v| vceqq_u8(v, vdupq_n_u8(b'\\')))),
        spaces: masks(tags.map(|v| vtstq_u8(v, vdupq_n_u8(3)))),
        punctuation: masks(tags.map(|v| vtstq_u8(v, vdupq_n_u8(28)))),
    }
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn equal(block: &[u8; 64], source: &[u8; 64], mut skip: u64) -> bool {
    let mut at = 0;
    let mut different = vdupq_n_u8(0);
    for chunk in block.as_chunks::<16>().0 {
        let mask = skip as u16;
        let (a, b) = expand(mask);
        let control = vreinterpretq_u8_u64(vcombine_u64(vcreate_u64(a), vcreate_u64(b)));
        // SAFETY: Each step advances at most 16 bytes, so all four loads fit.
        let raw = unsafe { vld1q_u8(chunk.as_ptr()) };
        let input = unsafe { vld1q_u8(source[at..].as_ptr()) };
        let xor = veorq_u8(vqtbl1q_u8(input, control), raw);
        different = vorrq_u8(different, vbicq_u8(xor, vcgeq_u8(control, vdupq_n_u8(128))));
        at += mask.count_zeros() as usize;
        skip >>= 16;
    }
    vmaxvq_u8(different) == 0
}

#[inline]
#[target_feature(enable = "neon")]
pub(super) fn pack(block: &[u8; 64], out: &mut [u8; 64], mut skip: u64) {
    let mut at = 0;
    for chunk in block.as_chunks::<16>().0 {
        let mask = skip as u16;
        let (a, b) = super::routes::packed(mask);
        let control = vreinterpretq_u8_u64(vcombine_u64(vcreate_u64(a), vcreate_u64(b)));
        // SAFETY: Each step advances at most eight output bytes, so all
        // eight stores fit, including the last one's unused lanes.
        let raw = unsafe { vld1q_u8(chunk.as_ptr()) };
        let both = vqtbl1q_u8(raw, control);
        unsafe { vst1_u8(out[at..].as_mut_ptr(), vget_low_u8(both)) };
        at += (mask as u8).count_zeros() as usize;
        unsafe { vst1_u8(out[at..].as_mut_ptr(), vget_high_u8(both)) };
        at += ((mask >> 8) as u8).count_zeros() as usize;
        skip >>= 16;
    }
}

#[inline]
pub(super) fn available() -> bool {
    cfg!(target_endian = "little") && std::arch::is_aarch64_feature_detected!("neon")
}

#[inline]
pub(super) fn parity(mut mask: u64) -> u64 {
    mask ^= mask << 1;
    mask ^= mask << 2;
    mask ^= mask << 4;
    mask ^= mask << 8;
    mask ^= mask << 16;
    mask ^ (mask << 32)
}
