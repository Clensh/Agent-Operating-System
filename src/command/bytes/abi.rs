//! A freestanding C ABI for test programs. Never linked into the worker.
#![no_std]

#[path = "../bytes.rs"]
mod bytes;
use bytes::{batch, class, reduce, runs};
mod program;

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
    // SAFETY: The caller guarantees a stable input for the call.
    let Some(bytes) = (unsafe { input_slice(data, len) }) else {
        return u64::MAX;
    };
    op.run(bytes)
}

/// Count members or find a one-based position in a set of bytes.
/// Zero means no match for a search. Bad arguments return u64::MAX.
///
/// # Safety
/// The data requirements of aos_reduce_bytes_v1 apply. A non-null mask
/// points to 32 initialized bytes in one allocation. It can overlap the
/// input and must remain unchanged for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_classify_bytes_v1(
    data: *const u8,
    len: usize,
    code: u32,
    members: *const u8,
) -> u64 {
    let Ok(query) = bytes::class::Query::try_from(code) else {
        return u64::MAX;
    };
    // SAFETY: The mask is byte-aligned. The caller provides all 32 bytes.
    let Some(set) = (unsafe { members.cast::<bytes::class::Mask>().as_ref() }) else {
        return u64::MAX;
    };
    // SAFETY: The caller guarantees a stable input for the call.
    let Some(input) = (unsafe { input_slice(data, len) }) else {
        return u64::MAX;
    };
    query.run(set, input)
}

fn valid_batch<T>(operations: *const T, count: usize, results: *mut u64) -> bool {
    (1..=bytes::batch::MAX_CHECKS).contains(&count)
        && !operations.is_null()
        && operations.is_aligned()
        && !results.is_null()
        && results.is_aligned()
}

/// Evaluate one ordered mix of the numeric and byte-set operations.
///
/// # Safety
/// The input rules are those of aos_reduce_many_v1. Each operation is
/// exactly 33 initialized bytes. Results must be writable and separate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_check_many_v1(
    data: *const u8,
    len: usize,
    operations: *const u8,
    count: usize,
    results: *mut u64,
) -> u32 {
    if !valid_batch(operations, count, results) {
        return 0;
    }
    // SAFETY: The caller guarantees stable and initialized inputs.
    let Some(input) = (unsafe { input_slice(data, len) }) else {
        return 0;
    };
    // SAFETY: Records are byte-aligned and count is bounded.
    let codes =
        unsafe { core::slice::from_raw_parts(operations.cast::<[u8; program::WIDTH]>(), count) };
    let written = program::apply(
        input,
        codes,
        0,
        |_, _| None,
        |i, value| {
            // SAFETY: i < count and the caller owns the disjoint output array.
            unsafe { results.add(i).write(value) };
        },
    );
    if written.is_some() { count as u32 } else { 0 }
}

/// Apply set queries in order. Never write partial results for a bad request.
///
/// # Safety
/// Pass a stable input as for aos_classify_bytes_v1, contiguous initialized
/// records of 33 bytes each (opcode, then mask), and a separate writable
/// array of count aligned u64s. Output must not overlap either input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_classify_many_v1(
    data: *const u8,
    len: usize,
    operations: *const u8,
    count: usize,
    results: *mut u64,
) -> u32 {
    use bytes::class::{Query, group::Check};
    if !valid_batch(operations, count, results) {
        return 0;
    }
    // SAFETY: The caller guarantees that each input stays readable.
    let Some(input) = (unsafe { input_slice(data, len) }) else {
        return 0;
    };
    // SAFETY: A record has alignment 1. The validated count bounds the read.
    let codes = unsafe { core::slice::from_raw_parts(operations.cast::<[u8; 33]>(), count) };
    // On short inputs, consulting a shared alphabet costs more than
    // reading the bytes. Do not copy every mask into a larger plan.
    if len < 768 || count == 1 {
        if codes
            .iter()
            .any(|op| Query::try_from(u32::from(op[0])).is_err())
        {
            return 0;
        }
        for (i, [code, mask @ ..]) in codes.iter().enumerate() {
            let Ok(query) = Query::try_from(u32::from(*code)) else {
                return 0;
            };
            let value = query.run(mask, input);
            // SAFETY: All codes are valid. The caller provides count slots.
            unsafe { results.add(i).write(value) };
        }
        return count as u32;
    }
    let mut buffer = [Check::new(Query::Count, [0; 32]); bytes::batch::MAX_CHECKS];
    let Some(checks) = buffer.get_mut(..count) else {
        return 0;
    };
    for (check, &[code, mask @ ..]) in checks.iter_mut().zip(codes) {
        let Ok(query) = Query::try_from(u32::from(code)) else {
            return 0;
        };
        *check = Check::new(query, mask);
    }
    runs::extend(&mut [], checks, input, 0);
    for (i, c) in checks.iter().enumerate() {
        // SAFETY: The disjoint output array has exactly count usable slots.
        unsafe { results.add(i).write(c.value) };
    }
    count as u32
}

/// Check a batch before touching output. Zero indicates an invalid request.
///
/// # Safety
/// The same data requirements as aos_reduce_bytes_v1 apply. For valid lengths
/// and non-null aligned pointers, the caller provides 2 * count initialized
/// u32s and count writable u64s. The output must not overlap any input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_reduce_many_v1(
    data: *const u8,
    len: usize,
    operations: *const u32,
    count: usize,
    results: *mut u64,
) -> u32 {
    use bytes::{
        batch::{Check, MAX_CHECKS},
        reduce::Op,
    };
    if !valid_batch(operations, count, results) {
        return 0;
    }
    // SAFETY: Bounded length, valid allocation and immutability per caller.
    let Some(input) = (unsafe { input_slice(data, len) }) else {
        return 0;
    };
    // SAFETY: The caller provides count adjacent pairs. The pointer alignment
    // and count are checked above. A pair has the same alignment as a u32.
    let codes = unsafe { core::slice::from_raw_parts(operations.cast::<[u32; 2]>(), count) };
    if let &[[code, arg]] = codes {
        let Ok(op) = Op::try_from((code, arg)) else {
            return 0;
        };
        // SAFETY: For one check the caller supplies one writable slot.
        unsafe { results.write(op.run(input)) };
        return 1;
    }
    // Short lists account for most calls. Avoid initializing 32 slots
    // every time, without exposing uninitialized state to the reducer.
    let mut small;
    let mut full;
    let buffer: &mut [Check] = if count <= 8 {
        small = [Check::new(Op::Sum); 8];
        &mut small
    } else {
        full = [Check::new(Op::Sum); MAX_CHECKS];
        &mut full
    };
    let Some(checks) = buffer.get_mut(..count) else {
        return 0;
    };
    for (check, &[code, arg]) in checks.iter_mut().zip(codes) {
        let Ok(op) = Op::try_from((code, arg)) else {
            return 0;
        };
        *check = Check::new(op);
    }
    // Each search can now look at the nearest end of the entire input.
    runs::extend(checks, &mut [], input, 0);
    for (i, check) in checks.iter().enumerate() {
        // SAFETY: i < count and the caller owns the disjoint output array.
        unsafe { results.add(i).write(check.value) };
    }
    count as u32
}

// SAFETY: A nonempty range of valid length must be initialized and readable
// within a single allocation, with no writes for the returned slice's lifetime.
unsafe fn input_slice<'a>(data: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if data.is_null() || len > isize::MAX as usize || len > u32::MAX as usize {
        return None;
    }
    // SAFETY: The caller supplies the guarantees above.
    Some(unsafe { core::slice::from_raw_parts(data, len) })
}
