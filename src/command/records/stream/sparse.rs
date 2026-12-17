//! Prove small permutations without a lookup and decrement per matching row.
//! A miss returns to the counter for the exact first offending position.
use super::{Index, MAX_LENGTH};
use crate::command::{bytes::difference, records::Slot};
use memchr::{memchr, memrchr};
use std::{io, time::Instant};

const LIMIT: usize = 32;

impl Index {
    pub(super) fn same_records(&self, data: &[u8], deadline: Instant) -> io::Result<bool> {
        if self.text.len() != data.len() {
            return Ok(false);
        }
        if data.len() < 16 << 10 {
            return Ok(self.text == data);
        }
        let Some(at) = difference(&self.text, data) else {
            return Ok(true);
        };
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let d = self.separator.byte();
        let start = memrchr(d, &self.text[..at]).map_or(0, |p| p + 1);
        let same = equivalent(&self.text[start..], &data[start..], d) || moved(self, data, start);
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(same)
    }
}

// Remove an equal prefix one whole record at a time. Only the mismatching
// rows need to be retained. Sorting preserves multiplicities, even when
// the two values at a given position have different lengths.
fn equivalent(mut left: &[u8], mut right: &[u8], d: u8) -> bool {
    let mut before = [&[][..]; LIMIT];
    let mut after = [&[][..]; LIMIT];
    let mut used = 0;
    while let Some(at) = difference(left, right) {
        if used == LIMIT {
            return false;
        }
        let start = memrchr(d, &left[..at]).map_or(0, |p| p + 1);
        let Some(a) = record_end(left, start, at, d) else {
            return false;
        };
        let Some(b) = record_end(right, start, at, d) else {
            return false;
        };
        before[used] = &left[start..a];
        after[used] = &right[start..b];
        used += 1;
        left = &left[a + 1..];
        right = &right[b + 1..];
    }
    before[..used].sort_unstable();
    after[..used].sort_unstable();
    before[..used] == after[..used]
}

fn record_end(data: &[u8], start: usize, at: usize, d: u8) -> Option<usize> {
    let end = data.len().min(start + MAX_LENGTH + 1);
    memchr(d, data.get(at..end)?).map(|pos| pos + at)
}

// A merge of parallel chunks can change A B C to B A C. Use the existing
// index to suggest a split, then verify every byte at record boundaries.
fn moved(index: &Index, data: &[u8], start: usize) -> bool {
    let old = &index.text[start..];
    let new = &data[start..];
    let d = index.separator.byte();
    // The first row can lie in the middle of a run of duplicates.
    // The next distinct key can suggest its boundary in that case.
    let sample = &new[..new.len().min(2 * (MAX_LENGTH + 1))];
    for (begin, end, _) in super::super::groups(sample, d, true).take(2) {
        let Slot::Match(slot) = index.find(&sample[begin..end]) else {
            return false;
        };
        let Some(split) = (index.unique[slot] as usize).checked_sub(start + begin) else {
            continue;
        };
        if split > 0 && old[split - 1] == d && transposed(old, new, split, d) {
            return true;
        }
    }
    false
}

fn transposed(old: &[u8], new: &[u8], split: usize, d: u8) -> bool {
    let b = &old[split..];
    let common = difference(b, new).unwrap_or(b.len());
    let Some(last) = memrchr(d, &new[..common]) else {
        return false;
    };
    let cut = last + 1;
    let tail = cut + split;
    if difference(&new[cut..tail], &old[..split]).is_none()
        && difference(&new[tail..], &old[tail..]).is_none()
    {
        return true;
    }
    // A repeated block may have supplied an earlier copy. The end of the
    // equal run still predicts the wrap point in a circular permutation.
    let other = new.len() - cut;
    old[other - 1] == d
        && difference(&new[cut..], &old[..other]).is_none()
        && difference(&new[..cut], &old[other..]).is_none()
}

#[cfg(test)]
mod tests;
