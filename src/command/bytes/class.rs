//! Membership of an arbitrary set of bytes. Bit (b & 7) of byte (b >> 3)
//! describes b, independent of host integer size, byte order or alignment.
#[path = "class/group.rs"]
pub(crate) mod group;
#[cfg(target_arch = "wasm32")]
#[path = "class/simd128.rs"]
mod simd128;
#[cfg(test)]
#[path = "class/tests.rs"]
mod tests;
#[cfg(target_arch = "x86_64")]
#[path = "class/avx2.rs"]
mod vector;
#[cfg(target_arch = "aarch64")]
#[path = "class/neon.rs"]
mod vector;

pub(crate) type Mask = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Query {
    Count,
    Find { outside: bool, reverse: bool },
}

impl TryFrom<u32> for Query {
    type Error = ();
    fn try_from(code: u32) -> Result<Self, ()> {
        match code {
            4 => Ok(Self::Count),
            16..=19 => Ok(Self::Find {
                outside: code & 1 != 0,
                reverse: code & 2 != 0,
            }),
            _ => Err(()),
        }
    }
}

#[inline(always)]
fn contains(set: &Mask, b: u8) -> bool {
    set[usize::from(b >> 3)] & (1 << (b & 7)) != 0
}

impl Query {
    pub(crate) fn run(self, set: &Mask, bytes: &[u8]) -> u64 {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if bytes.len() >= vector::MIN_BYTES && vector::available() {
            // SAFETY: Host and OS support for this vector path were checked.
            return unsafe { vector::run(self, set, bytes) };
        }
        #[cfg(target_arch = "wasm32")]
        if bytes.len() >= 32 {
            return simd128::run(self, set, bytes);
        }
        self.scalar(set, bytes)
    }

    fn scalar(self, set: &Mask, bytes: &[u8]) -> u64 {
        match self {
            Self::Count => bytes.iter().map(|&b| u64::from(contains(set, b))).sum(),
            Self::Find { outside, reverse } => {
                let hit = |&b: &u8| contains(set, b) != outside;
                let pos = if reverse {
                    bytes.iter().rposition(hit)
                } else {
                    bytes.iter().position(hit)
                };
                pos.map_or(0, |i| i as u64 + 1)
            }
        }
    }
}

// Each byte maps to a run of BITS identical flags (one on x86/Wasm,
// four on NEON). Low bits represent the earliest nonmembers. Search the
// partial block first in reverse, last when scanning forward.
#[cfg(any(
    target_arch = "x86_64",
    target_arch = "wasm32",
    target_arch = "aarch64"
))]
#[inline(always)]
fn find<const N: usize, const BITS: u32>(
    set: &Mask,
    bytes: &[u8],
    outside: bool,
    reverse: bool,
    misses: impl Fn(&[u8; N]) -> u64,
) -> u64 {
    let (blocks, tail) = bytes.as_chunks::<N>();
    let invert = if outside {
        0
    } else {
        u64::MAX >> (64 - N as u32 * BITS)
    };
    let partial = || {
        let pos = Query::Find { outside, reverse }.scalar(set, tail);
        if pos == 0 {
            0
        } else {
            (blocks.len() * N) as u64 + pos
        }
    };
    if reverse {
        let pos = partial();
        if pos != 0 {
            return pos;
        }
        for (i, block) in blocks.iter().enumerate().rev() {
            let hits = misses(block) ^ invert;
            if hits != 0 {
                return (i * N) as u64 + u64::from((64 - hits.leading_zeros()) / BITS);
            }
        }
        return 0;
    }
    for (i, block) in blocks.iter().enumerate() {
        let hits = misses(block) ^ invert;
        if hits != 0 {
            return (i * N + 1) as u64 + u64::from(hits.trailing_zeros() / BITS);
        }
    }
    partial()
}
