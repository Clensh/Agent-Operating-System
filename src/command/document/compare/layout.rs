//! Prove that the larger input differs only in JSON layout. Keep the
//! original matcher as the authority for all failures and their offsets.
//! One side has already been validated. Outside strings, inserting or
//! removing whitespace next to punctuation cannot change a JSON token.
mod routes;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "aarch64")]
#[path = "layout/neon.rs"]
mod vector;
#[cfg(target_arch = "x86_64")]
#[path = "layout/avx.rs"]
mod vector;
use std::time::Instant;

pub(super) mod position;

pub(super) enum Layout {
    Equal,
    // These leading bytes of a compact reference matched complete
    // input blocks, excluding only verified formatting.
    Prefix(usize),
    Unknown,
}

// Probe substantial size differences. Equal-sized and tiny inputs
// already have inexpensive direct comparisons.
pub(super) fn compare(reference: &[u8], actual: &[u8], deadline: Instant) -> Layout {
    let reverse = reference.len() > actual.len();
    let (padded, compact) = if reverse {
        (reference, actual)
    } else {
        (actual, reference)
    };
    if compact.len() < 2048 || padded.len() - compact.len() < compact.len() / 32 {
        return Layout::Unknown;
    }
    match equivalent::<true>(padded, compact, deadline) {
        Layout::Prefix(_) if reverse => Layout::Unknown,
        result => result,
    }
}

fn equivalent<const DENSE: bool>(padded: &[u8], compact: &[u8], deadline: Instant) -> Layout {
    if !vector::available() {
        return Layout::Unknown;
    }
    // SAFETY: Runtime detection checked all target features used below.
    unsafe { blocks::<DENSE>(padded, compact, deadline) }
}

#[derive(Default)]
struct State {
    // All ones inside a string. The other three carries are single bits.
    string: u64,
    escaped: u64,  // The preceding block ended in an odd run of backslashes.
    boundary: u64, // The previous byte was whitespace or punctuation outside a string.
    pending: u64,  // Whitespace still needs a delimiter to its right.
}

struct Marks {
    quotes: u64,
    slashes: u64,
    spaces: u64,
    punctuation: u64,
}

impl State {
    fn start() -> Self {
        Self {
            boundary: 1,
            ..Self::default()
        }
    }

    #[inline]
    fn escaped_bytes(&mut self, slashes: u64) -> u64 {
        // Adding a one at the first backslash carries to the first
        // non-backslash. Only runs of odd length escape that next byte.
        // Bit -1 from the previous block is an odd starting position.
        const ODD: u64 = 0xaaaa_aaaa_aaaa_aaaa;
        let starts = slashes & !((slashes << 1) | self.escaped);
        let even = slashes.wrapping_add(starts & !ODD);
        let (odd, carry) = slashes.overflowing_add((starts & ODD) | self.escaped);
        self.escaped = u64::from(carry);
        ((even & ODD) | (odd & !ODD)) & !slashes
    }

    #[inline]
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "avx2,popcnt,pclmulqdq")
    )]
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
    fn skip(&mut self, marks: Marks) -> Option<u64> {
        let mut inside = marks.quotes;
        if marks.slashes | self.escaped != 0 {
            inside &= !self.escaped_bytes(marks.slashes);
        }
        // Prefix XOR of the unescaped quotes, including the opening quote.
        inside = vector::parity(inside) ^ self.string;
        self.string = 0u64.wrapping_sub(inside >> 63);

        let spaces = marks.spaces & !inside;
        let layout = spaces | (marks.punctuation & !inside);
        // Space runs without a separator on their left need one on the
        // right. Carry through those runs, including across block edges.
        // A pending run at the end of the document is trailing whitespace.
        let needs_right = (spaces & !((layout << 1) | self.boundary)) | self.pending;
        let (ends, carry) = spaces.overflowing_add(needs_right);
        self.pending = u64::from(carry);
        self.boundary = layout >> 63;
        (ends & !layout == 0).then_some(spaces)
    }
}

// The low and high nibbles select sets. Bits 0-1 mark CR, LF, tab and
// space. Bits 2-4 mark the braces, brackets, colon and comma.
const LOW: [u8; 16] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1 | 8, 4, 16, 1 | 4, 0, 0];
const HIGH: [u8; 16] = [1, 0, 2 | 16, 8, 0, 4, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0];

struct Stream<'a> {
    data: &'a [u8],
    state: State,
    tail: [u8; 64],
}

impl<'a> Stream<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            state: State::start(),
            tail: [b' '; 64],
        }
    }

    #[inline]
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "avx2,popcnt,pclmulqdq")
    )]
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
    fn block(&mut self) -> Option<(&[u8; 64], u64)> {
        let bytes = if let Some((chunk, rest)) = self.data.split_first_chunk::<64>() {
            self.data = rest;
            chunk
        } else {
            // A valid document ends outside a string. Pad the last block
            // with legal trailing spaces and never read beyond a slice.
            self.tail[..self.data.len()].copy_from_slice(self.data);
            self.data = &[];
            &self.tail
        };
        let skip = self.state.skip(vector::classify(bytes))?;
        Some((bytes, skip))
    }
}

// Most pairs have a compact side we can read directly. When both sides
// have formatting, retain at most one small window of significant bytes.
const WINDOW: usize = 1024;
struct Window<'a> {
    source: Stream<'a>,
    used: usize,
    bytes: [u8; WINDOW + 64],
}

impl Window<'_> {
    #[cfg_attr(
        target_arch = "x86_64",
        target_feature(enable = "avx2,popcnt,pclmulqdq")
    )]
    #[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
    fn refill(&mut self, left: usize, deadline: Instant) -> Option<&[u8]> {
        self.bytes.copy_within(self.used - left..self.used, 0);
        self.used = left;
        let mut blocks = 0;
        while self.used < WINDOW && !self.source.data.is_empty() {
            blocks += 1;
            if blocks % 1024 == 0 && Instant::now() >= deadline {
                return None;
            }
            let (block, mask) = self.source.block()?;
            vector::pack(block, self.bytes[self.used..].first_chunk_mut()?, mask);
            self.used += mask.count_zeros() as usize;
        }
        Some(&self.bytes[..self.used])
    }

    fn finished(&self) -> bool {
        self.source.state.string == 0
            && self
                .source
                .data
                .iter()
                .all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
    }
}

#[cfg_attr(
    target_arch = "x86_64",
    target_feature(enable = "avx2,popcnt,pclmulqdq")
)]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
unsafe fn blocks<const DENSE: bool>(padded: &[u8], data: &[u8], deadline: Instant) -> Layout {
    let mut large = Stream::new(padded);
    let mut small = Window {
        source: Stream::new(data),
        used: 0,
        bytes: [0; WINDOW + 64],
    };
    // This sample only selects a strategy. A later space in a presumed
    // compact input can cause a fallback, never an unchecked success.
    let both = data
        .first_chunk::<64>()
        .is_some_and(|chunk| State::start().skip(vector::classify(chunk)) != Some(0));
    let mut compact = if both { &[][..] } else { data };
    let mut tail = [0; 64];
    let (mut runs, mut prior, mut i) = (0, 0, 0);

    while !large.data.is_empty() {
        if i % 1024 == 0 && Instant::now() >= deadline {
            return Layout::Unknown;
        }
        i += 1;
        let Some((block, skip)) = large.block() else {
            return Layout::Unknown;
        };
        // Sparse edits and unmodified array rows favor slice comparisons.
        // Count distinct runs of whitespace in the first 256 bytes.
        if DENSE && i <= 4 {
            runs += (skip & !((skip << 1) | prior)).count_ones();
            prior = skip >> 63;
            if i == 4 && runs < 10 {
                return Layout::Unknown;
            }
        }
        let count = skip.count_zeros() as usize;
        if both && compact.len() < count {
            let left = compact.len();
            let Some(more) = small.refill(left, deadline) else {
                return Layout::Unknown;
            };
            compact = more;
        }
        let source = if let Some(full) = compact.first_chunk::<64>() {
            full
        } else {
            if count > compact.len() {
                return Layout::Unknown;
            }
            tail[..compact.len()].copy_from_slice(compact);
            &tail
        };
        if !vector::equal(block, source, skip) {
            // The mismatch block is excluded. In two-sided mode the
            // packed window has lost its original byte positions.
            return if both {
                Layout::Unknown
            } else {
                Layout::Prefix(data.len() - compact.len())
            };
        }
        compact = &compact[count..];
    }
    if compact.is_empty() && large.state.string == 0 && (!both || small.finished()) {
        Layout::Equal
    } else {
        Layout::Unknown
    }
}
