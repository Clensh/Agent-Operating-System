//! A freestanding C ABI for test programs. Never linked into the worker.
#![no_std]

#[path = "../bytes.rs"]
mod bytes;

/// Return zero for equality, a one-based mismatch or usize::MAX on bad arguments.
///
/// # Safety
/// Each nonempty, non-null argument of valid length must point to a readable
/// range of initialized bytes in one allocation. Neither range may be modified
/// for the duration of this call. The buffers can overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_compare_bytes_v1(
    expected: *const u8,
    n: usize,
    actual: *const u8,
    m: usize,
) -> usize {
    if n > isize::MAX as usize
        || m > isize::MAX as usize
        || (expected.is_null() && n != 0)
        || (actual.is_null() && m != 0)
    {
        return usize::MAX;
    }
    if n == 0 || m == 0 {
        return usize::from(n != m);
    }
    // SAFETY: Null and oversized buffers were rejected above. The caller
    // provides the validity and lifetime guarantees for both shared slices.
    let (a, b) = unsafe {
        (
            core::slice::from_raw_parts(expected, n),
            core::slice::from_raw_parts(actual, m),
        )
    };
    bytes::difference(a, b).map_or(0, |i| i + 1)
}

/// Reduce up to u32::MAX bytes. Invalid arguments return u64::MAX.
///
/// # Safety
/// A nonempty, non-null argument of valid length must point to a readable
/// range of initialized bytes in one allocation. It must remain unchanged
/// for the call. No reference is kept after returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_reduce_bytes_v1(
    data: *const u8,
    len: usize,
    code: u32,
    arg: u32,
) -> u64 {
    let Ok(op) = bytes::reduce::Op::try_from((code, arg)) else {
        return u64::MAX;
    };
    if len == 0 {
        return op.run(&[]);
    }
    if data.is_null() || len > isize::MAX as usize || len > u32::MAX as usize {
        return u64::MAX;
    }
    // SAFETY: Null and oversized buffers were rejected above. The caller
    // guarantees that the byte range stays valid until we return.
    op.run(unsafe { core::slice::from_raw_parts(data, len) })
}
