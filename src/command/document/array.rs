//! Bound the work to find the last complete child in a proven byte prefix.
//! Flat arrays already have a directly searchable list of children. Nested
//! ones need only one entry per full block, even for irregular subtrees.
use super::{Item, Plan};

pub(super) const PREFIX_MIN: usize = 4096;
const BLOCK: usize = 64;

impl Item {
    pub(super) fn indexed_array(self) -> bool {
        self.size >= BLOCK as u32 && self.end - self.begin >= PREFIX_MIN as u32
    }

    pub(super) fn flat(self, id: usize) -> bool {
        id + 1 + self.size as usize == self.next as usize
    }
}

impl Plan {
    pub(super) fn index_array(&mut self, id: usize, item: &mut Item) {
        // Four bytes per full block fit in the space already reserved
        // for the reference's punctuation. No separate child table.
        item.first = self.names.len() as u32;
        let mut next = id + 1;
        for _ in 0..item.size as usize / BLOCK {
            for _ in 1..BLOCK {
                next = self.items[next].next as usize;
            }
            self.names.extend_from_slice(&(next as u32).to_le_bytes());
            next = self.items[next].next as usize;
        }
    }

    pub(super) fn covered_end(
        &self,
        id: usize,
        mut next: usize,
        item: Item,
        cut: usize,
    ) -> (usize, usize) {
        let stop = item.next as usize;
        if item.flat(id) {
            let count = self.items[next..stop].partition_point(|c| c.end as usize <= cut);
            let end = if count == 0 {
                0
            } else {
                self.items[next + count - 1].end as usize
            };
            return (next + count, end);
        }
        let start = item.first as usize;
        let bytes = item.size as usize / BLOCK * 4;
        let blocks = self.names[start..start + bytes].as_chunks::<4>().0;
        let count = blocks.partition_point(|&offset| {
            self.items[u32::from_le_bytes(offset) as usize].end as usize <= cut
        });
        let mut end = 0;
        if count > 0
            && let anchor = u32::from_le_bytes(blocks[count - 1]) as usize
            && anchor >= next
        {
            let child = self.items[anchor];
            next = child.next as usize;
            end = child.end as usize;
        }
        while next < stop {
            let child = self.items[next];
            if child.end as usize > cut {
                break;
            }
            end = child.end as usize;
            next = child.next as usize;
        }
        (next, end)
    }
}
