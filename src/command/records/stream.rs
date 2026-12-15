mod advance;
use super::{Index, MAX_LENGTH, Summary};
use crate::command::compare::Comparison;
use advance::Advance;
use std::io;
use tokio::io::AsyncReadExt;

struct Cursor<'a, N> {
    index: &'a Index,
    counts: Vec<N>,
    next: usize,
    matched: usize,
    bytes: u64,
}

impl<N: Copy + PartialEq + From<u8> + std::ops::SubAssign> Cursor<'_, N>
where
    Self: Advance,
{
    fn take(&mut self, record: &[u8]) -> bool {
        // Ordered runs are common even in an unordered stream. Predict the
        // next distinct value, or another copy of this one, before hashing.
        let index = self.index;
        let slot = if index
            .unique
            .get(self.next)
            .is_some_and(|&e| index.matches(e, record))
        {
            self.next
        } else if let super::Slot::Match(id) = index.find(record) {
            id
        } else {
            return false;
        };
        self.charge(slot, record.len())
    }

    fn charge(&mut self, slot: usize, length: usize) -> bool {
        let count = &mut self.counts[slot];
        if *count == N::from(0) {
            return false;
        }
        *count -= N::from(1);
        self.next = slot + usize::from(*count == N::from(0));
        self.matched += 1;
        self.bytes += length as u64 + 1;
        true
    }

    // For irregular input, overlap independent table reads. Resolve in
    // stream order so a rejection still has its exact byte offset.
    fn batch(&mut self, data: &[u8]) -> Option<usize> {
        let mut pending = [(&[] as &[u8], super::Probe::default()); 16];
        let mut at = 0;
        let mut n = 0;
        for (next, end) in pending
            .iter_mut()
            .zip(memchr::memchr_iter(self.index.separator.byte(), data))
        {
            let record = &data[at..end];
            if record.len() > MAX_LENGTH {
                break;
            }
            *next = (record, self.index.lookup(record));
            at = end + 1;
            n += 1;
        }
        for &(piece, probe) in &pending[..n] {
            let super::Slot::Match(id) = self.index.resolve(piece, probe) else {
                return None;
            };
            if !self.charge(id, piece.len()) {
                return None;
            }
        }
        Some(at)
    }

    fn consume(&mut self, block: &[u8], partial: &mut Vec<u8>) -> bool {
        let mut begin = 0;
        let runs = Self::DISTINCT || self.index.grouped;
        let mut misses = 0;
        if partial.is_empty() && runs {
            begin = self.advance(block);
        }
        while let Some(delta) = memchr::memchr(self.index.separator.byte(), &block[begin..]) {
            let end = begin + delta;
            let piece = &block[begin..end];
            if piece.len() + partial.len() > MAX_LENGTH {
                return false;
            }
            let whole = if partial.is_empty() {
                piece
            } else {
                partial.extend_from_slice(piece);
                partial.as_slice()
            };
            let predicted = self.next;
            if !self.take(whole) {
                return false;
            }
            partial.clear();
            begin = end + 1;
            // A confirmed prediction suggests a run. Arbitrary permutations
            // should not pay for another random offset lookup per record.
            if runs && (self.next == predicted + 1 || (!Self::DISTINCT && self.next == predicted)) {
                begin += self.advance(&block[begin..]);
                misses = 0;
            } else if self.index.unique.len() >= 16 * 1024 {
                misses += 1;
                if misses >= 3 {
                    let Some(consumed) = self.batch(&block[begin..]) else {
                        return false;
                    };
                    begin += consumed;
                }
            }
        }
        let rest = &block[begin..];
        if rest.len() + partial.len() > MAX_LENGTH {
            return false;
        }
        partial.extend_from_slice(rest);
        true
    }
}

impl Index {
    pub(in crate::command) async fn check(
        &self,
        pipe: impl tokio::io::AsyncRead + Unpin,
    ) -> io::Result<Comparison> {
        if self.total == self.unique.len() {
            let mut remaining = Vec::new();
            remaining
                .try_reserve_exact(self.total)
                .map_err(io::Error::other)?;
            remaining.resize(self.total, 1_u8);
            return self.read_stream(pipe, remaining).await;
        }
        let mut counts = Vec::new();
        counts
            .try_reserve_exact(self.counts.len())
            .map_err(io::Error::other)?;
        counts.extend_from_slice(&self.counts);
        self.read_stream(pipe, counts).await
    }

    async fn read_stream<'a, N: Copy + PartialEq + From<u8> + std::ops::SubAssign>(
        &'a self,
        mut pipe: impl tokio::io::AsyncRead + Unpin,
        counts: Vec<N>,
    ) -> io::Result<Comparison>
    where
        Cursor<'a, N>: Advance,
    {
        let mut cursor = Cursor {
            index: self,
            counts,
            next: 0,
            matched: 0,
            bytes: 0,
        };
        let mut partial = Vec::with_capacity(MAX_LENGTH);
        let mut block = vec![0; 128 << 10];
        let mut actual = 0;
        let mut slice = 0;
        loop {
            let n = pipe.read(&mut block).await?;
            if n == 0 {
                break;
            }
            actual += n as u64;
            if !cursor.consume(&block[..n], &mut partial) {
                actual = actual
                    .saturating_add(crate::command::compare::drain(&mut pipe, &mut block).await?);
                break;
            }
            // Yield between bounded batches so sustained producers cannot
            // keep other groups, stderr, or deadline checks waiting.
            slice += n;
            if slice >= 1 << 20 {
                tokio::task::yield_now().await;
                slice = 0;
            }
        }
        // No count can be overdrawn. Consuming exactly total records
        // therefore proves all counts reached zero, including duplicates.
        let complete = cursor.matched == self.total && actual == cursor.bytes;
        Ok(Comparison {
            expected_bytes: self.len(),
            actual_bytes: actual,
            first_difference: (!complete).then_some(cursor.bytes + 1),
            records: Some(Summary {
                separator: self.separator,
                expected: self.total,
                matched: cursor.matched,
            }),
        })
    }
}

#[cfg(test)]
mod tests;
