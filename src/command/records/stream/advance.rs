//! Match long stretches directly against reference bytes. Every move
//! charges only complete records still available in this stream.
use super::Cursor;

pub(super) trait Advance {
    const DISTINCT: bool;
    fn advance(&mut self, data: &[u8]) -> usize;
}

impl Advance for Cursor<'_, u8> {
    const DISTINCT: bool = true;

    // Distinct references have one offset per record. Equal runs can
    // be compared as bytes, then committed up to a complete boundary.
    fn advance(&mut self, data: &[u8]) -> usize {
        let keys = &self.index.unique;
        let begin = self.next;
        let Some(&after) = keys.get(begin + 3) else {
            return 0;
        };
        let at = keys[begin] as usize;
        let width = (after as usize) - at;
        if data.get(width - 1) != Some(&self.index.separator.byte()) {
            return 0;
        }
        let remaining = &self.index.text[at..];
        let count = crate::command::bytes::difference(remaining, data).unwrap_or(remaining.len());
        if count < width {
            return 0;
        }
        let end = if count == remaining.len() {
            keys.len()
        } else {
            begin + keys[begin + 1..].partition_point(|&p| p as usize <= at + count)
        };
        // Stop at the first spent key. Retrying the whole prefix one
        // record at a time would make one late duplicate quadratic.
        let mark = &mut self.counts[begin..end];
        let count = if mark.contains(&0) {
            mark.iter().take_while(|&&n| n != 0).count()
        } else {
            mark.len()
        };
        mark[..count].fill(0);
        let end = begin + count;
        let consumed = keys.get(end).map_or(self.index.text.len(), |&p| p as usize) - at;
        self.matched += end - begin;
        self.bytes += consumed as u64;
        self.next = end;
        consumed
    }
}

impl Advance for Cursor<'_, u32> {
    const DISTINCT: bool = false;

    // When each distinct key occupies one uninterrupted span, its length
    // and multiplicity give the exact byte stride. A key can have fewer
    // copies left after a previous permutation. Stop at that boundary.
    fn advance(&mut self, data: &[u8]) -> usize {
        let index = self.index;
        let offsets = &index.unique;
        let end = |id: usize| {
            offsets
                .get(id + 1)
                .map_or(index.text.len(), |&p| p as usize)
        };
        let mut id = self.next;
        let Some(&first) = offsets.get(id) else {
            return 0;
        };
        let copies = index.counts[id];
        let left = self.counts[id];
        if left == 0 {
            return 0;
        }
        let mut start = first as usize;
        if left < copies {
            start += (end(id) - start) / copies as usize * (copies - left) as usize;
        }
        let reference = &index.text[start..];
        let equal = crate::command::bytes::difference(reference, data).unwrap_or(reference.len());
        let limit = start + equal;
        let mut at = start;
        while at < limit && id < offsets.len() {
            let after = end(id);
            let copies = index.counts[id];
            let left = self.counts[id];
            if after <= limit && (id == self.next || left == copies) {
                self.counts[id] = 0;
                self.matched += left as usize;
                at = after;
                id += 1;
                continue;
            }
            if copies > 1 && left > 0 {
                let width = (after - offsets[id] as usize) / copies as usize;
                let n = ((limit - at) / width).min(left as usize);
                self.counts[id] -= n as u32;
                self.matched += n;
                at += width * n;
                id += usize::from(self.counts[id] == 0);
            }
            break;
        }
        self.next = id;
        self.bytes += (at - start) as u64;
        at - start
    }
}
