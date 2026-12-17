//! Membership of an arbitrary set of bytes. Bit (b & 7) of byte (b >> 3)
//! describes b, independent of host integer size, byte order or alignment.
#[cfg(any(
    test,
    target_arch = "aarch64",
    target_arch = "x86_64",
    target_arch = "wasm32"
))]
#[path = "class/band.rs"]
mod band;
#[cfg(any(
    test,
    target_arch = "aarch64",
    target_arch = "x86_64",
    target_arch = "wasm32"
))]
#[path = "class/field.rs"]
mod field;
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
        // A delimiter near the requested end can answer the query before
        // even probing the CPU. Short inputs go straight to dispatch.
        #[cfg(target_arch = "x86_64")]
        if let Self::Find { outside, reverse } = self
            && bytes.len() >= 512
        {
            for i in 0..4 {
                let at = if reverse { bytes.len() - 1 - i } else { i };
                if contains(set, bytes[at]) != outside {
                    return (at + 1) as u64;
                }
            }
        }
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if bytes.len() >= vector::MIN_BYTES && vector::use_for(bytes.len()) {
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

#[cfg(any(
    target_arch = "x86_64",
    target_arch = "wasm32",
    target_arch = "aarch64"
))]
#[inline(always)]
fn position<const BITS: u32>(hits: u64, reverse: bool) -> u64 {
    u64::from(if reverse {
        (64 - hits.leading_zeros()) / BITS
    } else {
        1 + hits.trailing_zeros() / BITS
    })
}

// Each byte maps to a run of BITS identical flags (one on x86/Wasm,
// four on NEON). Low bits represent the earliest nonmembers. Check the
// overlapping block first in reverse, last when scanning forward.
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
    let Some(last) = bytes.last_chunk::<N>() else {
        return Query::Find { outside, reverse }.scalar(set, bytes);
    };
    let invert = if outside {
        0
    } else {
        u64::MAX >> (64 - N as u32 * BITS)
    };
    visit(bytes, last, reverse, |block| {
        let hits = misses(block) ^ invert;
        (hits != 0).then(|| position::<BITS>(hits, reverse))
    })
}

// A final unaligned load covers the tail. It stays inside the slice.
// None of its overlapping lanes can displace an earlier match.
#[cfg(any(
    target_arch = "aarch64",
    target_arch = "x86_64",
    target_arch = "wasm32"
))]
#[inline(always)]
fn visit<const N: usize>(
    bytes: &[u8],
    last: &[u8; N],
    reverse: bool,
    position: impl Fn(&[u8; N]) -> Option<u64>,
) -> u64 {
    let (blocks, tail) = bytes.as_chunks::<N>();
    let hit = |start: usize, block| position(block).map(|p| start as u64 + p);
    let partial = || {
        if tail.is_empty() {
            None
        } else {
            hit(bytes.len() - N, last)
        }
    };
    let mut full = blocks.iter().enumerate();
    let at = |(i, block)| hit(i * N, block);
    if reverse {
        partial().or_else(|| full.rev().find_map(at))
    } else {
        full.find_map(at).or_else(partial)
    }
    .unwrap_or(0)
}
