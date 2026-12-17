//! Some byte sets are a single test of fixed bits, e.g. (b & 0xC0) == 0x80.
//! Prove that for the entire bitmap before dispensing with table lookups.
use super::Mask;
#[cfg(test)]
#[path = "field_tests.rs"]
mod tests;

#[derive(Clone, Copy, Default)]
pub(super) struct Field {
    pub bits: u8,
    pub value: u8,
    pub inverted: bool,
}

impl Field {
    pub(super) fn recognize(mask: &Mask) -> Option<Self> {
        let mut words = [0u64; 4];
        let mut size = 0;
        for (word, &part) in words.iter_mut().zip(mask.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(part);
            size += word.count_ones();
        }
        if size == 0 || size == 256 {
            return Some(Self {
                inverted: size == 0,
                ..Self::default()
            });
        }
        // The smaller side must contain one entry for every assignment
        // to the free bits. With exactly one fixed bit either side works.
        let inverted = size > 128;
        if inverted {
            size = 256 - size;
            words = words.map(|w| !w);
        }
        if !size.is_power_of_two() {
            return None;
        }
        let mut first = u8::MAX;
        let mut last = 0;
        for (bank, &word) in words.iter().enumerate() {
            if word != 0 {
                let base = (bank as u8) << 6;
                first = first.min(base | word.trailing_zeros() as u8);
                last = base | (63 - word.leading_zeros() as u8);
            }
        }
        let free = first ^ last;
        if free & first != 0 || free.count_ones() != size.trailing_zeros() {
            return None;
        }
        // Recreate a 64-bit row by copying the lowest set bit through
        // each free position. The two high bits select the matching rows.
        let bits = !free;
        let mut row = 1u64 << (first & 63);
        let mut low = free & 63;
        while low != 0 {
            row |= row << (low & low.wrapping_neg());
            low &= low - 1;
        }
        for (bank, &word) in words.iter().enumerate() {
            let selected = bank as u8 & (bits >> 6) == first >> 6;
            let expected = if selected { row } else { 0 };
            if word != expected {
                return None;
            }
        }
        Some(Self {
            bits,
            value: first,
            inverted,
        })
    }

    #[cfg(test)]
    fn matches(self, b: u8) -> bool {
        b & self.bits == self.value
    }
}

pub(super) const MIN_BYTES: usize = 16 * 1024;
