//! Collapse adjacent proven runs and their separators into one contribution
//! per distinct byte. Track relative positions to preserve search order.
use super::{Run, batch, group, probe};

pub(in super::super) struct Table {
    // Each input chunk is bounded by u32::MAX. First and last are
    // one-based within the table, independent of any previous chunks.
    count: [u32; 256],
    first: [u32; 256],
    last: [u32; 256],
    seen: [u8; 256],
    used: usize,
    len: usize,
}

impl Table {
    fn new() -> Self {
        // Keep this object usable without libc.
        let z = core::hint::black_box(0_u32);
        Self {
            count: [z; 256],
            first: [z; 256],
            last: [z; 256],
            seen: [0; 256],
            used: 0,
            len: 0,
        }
    }

    fn add(&mut self, unit: &[u8], copies: usize) {
        let start = self.len;
        self.len += unit.len() * copies;
        let final_start = self.len - unit.len();
        for (i, &b) in unit.iter().enumerate() {
            let at = usize::from(b);
            if self.count[at] == 0 {
                // The first occurrence of a byte can occupy at most one
                // of the 256 slots. Avoid a dependency on a panic runtime.
                if let Some(slot) = self.seen.get_mut(self.used) {
                    *slot = b;
                    self.used += 1;
                }
                self.first[at] = (start + i + 1) as u32;
            }
            self.count[at] += copies as u32;
            self.last[at] = (final_start + i + 1) as u32;
        }
    }

    pub(in super::super) fn frequency(&self, b: u8) -> u64 {
        u64::from(self.count[usize::from(b)])
    }

    pub(in super::super) fn values(&self) -> impl Iterator<Item = u8> + '_ {
        self.seen.iter().take(self.used).copied()
    }

    pub(in super::super) fn locate(&self, reverse: bool, matches: impl Fn(u8) -> bool) -> u64 {
        if reverse {
            self.values()
                .filter(|&b| matches(b))
                .map(|b| u64::from(self.last[usize::from(b)]))
                .max()
                .unwrap_or(0)
        } else {
            self.values()
                .find(|&b| matches(b))
                .map_or(0, |b| u64::from(self.first[usize::from(b)]))
        }
    }
}

// Keep the table off the stack of the common path. Only probe adjacent
// spans here. The caller handles any longer gaps with the ordinary scans.
#[inline(never)]
pub(super) fn fold<'a>(
    plain: &mut [batch::Check],
    sets: &mut [group::Check],
    mut run: Run<'a>,
    offset: usize,
) -> &'a [u8] {
    let mut table = Table::new();
    loop {
        table.add(run.unit, run.copies);
        match probe(run.tail, 0) {
            Some(more) => {
                table.add(more.prefix, 1);
                run = more
            }
            None => break,
        }
    }
    for c in plain {
        c.combined(&table, offset)
    }
    for c in sets {
        c.combined(&table, offset)
    }
    run.tail
}

#[cfg(test)]
mod tests {
    use super::Table;

    #[test]
    fn all_bytes_fit_even_when_the_last_position_is_u32_max() {
        let mut table = Table::new();
        let alphabet = core::array::from_fn::<_, 256, _>(|i| 255 - i as u8);
        table.add(&alphabet, 1);
        table.add(&[255], u32::MAX as usize - alphabet.len());
        assert_eq!(table.values().collect::<Vec<_>>(), alphabet);
        assert_eq!(table.frequency(255), u64::from(u32::MAX) - 255);
        assert_eq!(table.locate(false, |b| b <= 1), 255);
        assert_eq!(table.locate(true, |b| b <= 1), 256);
        assert_eq!(table.locate(true, |b| b > 1), u64::from(u32::MAX));
        assert_eq!(table.locate(true, |_| false), 0);
    }
}
