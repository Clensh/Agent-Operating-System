//! One private, fixed-size scratch area per JavaScript isolate. The module
//! cannot reference host memory, make imports or transfer ownership.
#![no_std]
mod reduce;

#[panic_handler]
fn abort(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

const LEN: usize = 65536;
static mut SPACE: [u8; LEN] = [0; LEN];

#[unsafe(no_mangle)]
pub extern "C" fn start() -> *mut u8 {
    (&raw mut SPACE).cast::<u8>()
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
