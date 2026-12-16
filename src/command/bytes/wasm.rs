//! One private, fixed-size scratch area per JavaScript isolate. The module
//! cannot reference host memory, make imports or transfer ownership.
#![no_std]
#[path = "../bytes.rs"]
mod bytes;
use bytes::{batch, class, reduce, runs};
mod program;

#[panic_handler]
fn abort(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

const LEN: usize = 65536;
static mut SPACE: [u8; LEN] = [0; LEN];
static mut SET: class::Mask = [0; 32];

#[unsafe(no_mangle)]
pub extern "C" fn start() -> *mut u8 {
    (&raw mut SPACE).cast::<u8>()
}

#[unsafe(no_mangle)]
pub extern "C" fn mask_start() -> *mut u8 {
    (&raw mut SET).cast::<u8>()
}

#[unsafe(no_mangle)]
pub extern "C" fn classify(code: u32, len: usize) -> u32 {
    let Ok(query) = class::Query::try_from(code) else {
        return u32::MAX;
    };
    if len > LEN {
        return u32::MAX;
    }
    // SAFETY: These disjoint buffers are private non-shared linear memory.
    // The module never calls out or grows memory during a scan.
    unsafe {
        query.run(
            &*(&raw const SET),
            core::slice::from_raw_parts(start(), len),
        ) as u32
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn reduce(code: u32, arg: u32, len: usize) -> u32 {
    let Ok(op) = reduce::Op::try_from((code, arg)) else {
        return u32::MAX;
    };
    if len > LEN {
        return u32::MAX;
    }
    // SAFETY: The memory is non-shared, initialized, and exclusively owned
    // by this instance. There are no imports or calls back to the host.
    let input = unsafe { core::slice::from_raw_parts(start(), len) };
    op.run(input) as u32
}

const LIST: usize = batch::MAX_CHECKS;
static mut REQUEST: [[u8; program::WIDTH]; LIST] = [[0; program::WIDTH]; LIST];
static mut OUTPUT: [f64; LIST] = [0.; LIST];

#[unsafe(no_mangle)]
pub extern "C" fn request_start() -> *mut u8 {
    (&raw mut REQUEST).cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn output_start() -> *const f64 {
    (&raw const OUTPUT).cast()
}

// The high bit selects a bitmap. Otherwise the first four argument bytes
// encode the numeric argument in little-endian order. Persist numbers only.
// A caller can replace every byte of linear memory between successive calls.
#[unsafe(no_mangle)]
pub extern "C" fn extend(count: usize, len: usize, offset: usize) -> bool {
    if len > LEN || count == 0 || count > LIST || offset.checked_add(len).is_none() {
        return false;
    }
    // SAFETY: As above. No host memory, calls out or pointers supplied
    // by the caller. Numbers and raw bytes accept every bit pattern.
    let (data, request, out) = unsafe {
        (
            core::slice::from_raw_parts(start(), len),
            &(&*(&raw const REQUEST))[..count],
            &mut *(&raw mut OUTPUT),
        )
    };
    // Snapshot numeric state before borrowing output for the writes.
    let prior = *out;
    program::apply(
        data,
        request,
        offset,
        |i, limit| {
            let last = prior[i] as u64;
            (last <= limit && last as f64 == prior[i]).then_some(last)
        },
        |i, result| {
            // At most (2^32 - 1) * 255. Every legal result is exact.
            out[i] = result as f64;
        },
    )
    .is_some()
}
