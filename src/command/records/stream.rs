mod advance;
mod collect;
mod fixed;
mod sparse;
use super::{Index, MAX_LENGTH, Summary};
use crate::command::compare::Comparison;
use advance::Advance;
use std::{io, time::Instant};
use tokio::io::AsyncReadExt;

struct Cursor<'a, N> {
    index: &'a Index,
    counts: Vec<N>,
    next: usize,
    matched: usize,
    bytes: u64,
}

impl Index {
    fn distinct(&self) -> io::Result<Cursor<'_, u8>> {
        let mut remaining = Vec::new();
        remaining
            .try_reserve_exact(self.total)
            .map_err(io::Error::other)?;
        remaining.resize(self.total, 1_u8);
        Ok(Cursor::new(self, remaining))
    }

    fn counted(&self) -> io::Result<Cursor<'_, u32>> {
        let mut counts = Vec::new();
        counts
            .try_reserve_exact(self.counts.len())
            .map_err(io::Error::other)?;
        counts.extend_from_slice(&self.counts);
        Ok(Cursor::new(self, counts))
    }

    pub(in crate::command) async fn check(
        &self,
        pipe: impl tokio::io::AsyncRead + Unpin,
    ) -> io::Result<Comparison> {
        if self.counts.is_empty() {
            self.distinct()?.read_stream(pipe).await
        } else {
            self.counted()?.read_stream(pipe).await
        }
    }

    pub(in crate::command) fn check_bytes(
        &self,
        data: &[u8],
        deadline: Instant,
    ) -> io::Result<Option<usize>> {
        if self.same_records(data, deadline)? {
            return Ok(None);
        }
        if self.counts.is_empty() {
            self.distinct()?.compare(data, deadline)
        } else {
            self.counted()?.compare(data, deadline)
        }
    }
}

// Batch lookups hide latency on larger tables. Tiny sets are cheaper
// to walk one record at a time.
const MIN_BATCH_KEYS: usize = 192;

impl<'a, N: Copy + PartialEq + From<u8> + std::ops::SubAssign> Cursor<'a, N>
where
    Self: Advance,
{
    fn new(index: &'a Index, counts: Vec<N>) -> Self {
        Self {
            index,
            counts,
            next: 0,
            matched: 0,
            bytes: 0,
        }
    }

    #[inline]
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

    #[inline]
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
    #[inline(never)]
    fn batch(&mut self, data: &[u8]) -> Option<usize> {
        let mut pending = [(0u32, super::Probe::default()); 32];
        let mut at = 0;
        let mut n = 0;
        for (next, end) in pending
            .iter_mut()
            .zip(super::ends::Ends::new(self.index.separator.byte(), data))
        {
            let record = &data[at..end];
            if record.len() > MAX_LENGTH {
                break;
            }
            *next = (u32::try_from(end).ok()?, self.index.lookup(record));
            at = end + 1;
            n += 1;
        }
        // The first table read supplies the likely byte offset. Give
        // independent cache misses a head start, including for long paths.
        // This is a hint only. resolve still verifies the key and collisions.
        #[cfg(all(target_arch = "x86_64", target_feature = "sse"))]
        for &(_, probe) in &pending[..n] {
            use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
            if let Some(byte) = self.index.text.get(probe.entry.begin as usize) {
                // SAFETY: SSE is enabled and byte points into the live reference.
                unsafe { _mm_prefetch(std::ptr::from_ref(byte).cast(), _MM_HINT_T0) };
            }
        }
        let mut from = 0;
        for &(stop, probe) in &pending[..n] {
            let piece = &data[from..stop as usize];
            from = stop as usize + 1;
            let super::Slot::Match(id) = self.index.resolve(piece, probe) else {
                return None;
            };
            if !self.charge(id, piece.len()) {
                return None;
            }
        }
        Some(at)
    }

    // Two consecutive descending IDs predict a reverse traversal. Only
    // distinct references have exactly one whole record between offsets.
    fn descending(&mut self, data: &[u8]) -> usize {
        let keys = &self.index.unique;
        let mut used = 0;
        while let Some(id) = self.next.checked_sub(2) {
            let from = keys[id] as usize;
            let to = keys[id + 1] as usize;
            let width = to - from;
            let Some(actual) = data.get(used..used + width) else {
                break;
            };
            if !super::same_key(&self.index.text[from..to], actual) || !self.charge(id, width - 1) {
                break;
            }
            used += width;
        }
        used
    }

    // With scattered copies the next distinct key is not a useful
    // predictor. Process as many whole rows as possible, leaving an
    // unfinished row for the same split-record logic as ordered runs.
    fn interleaved(&mut self, data: &[u8]) -> Option<usize> {
        let mut at = self.repeat_prefix(data)?;
        if self.index.width > 1 {
            at += self.uniform(&data[at..])?;
        } else if self.index.unique.len() >= MIN_BATCH_KEYS {
            while at < data.len() {
                let n = self.batch(&data[at..])?;
                if n == 0 {
                    break;
                }
                at += n;
            }
        }
        Some(at)
    }

    fn consume(&mut self, block: &[u8], partial: &mut Vec<u8>) -> bool {
        let delimiter = self.index.separator.byte();
        let mut begin = 0;
        // Finish a record split by the previous read first. Once aligned,
        // both buffered and streamed inputs can take the same bulk paths.
        if !partial.is_empty() {
            let end = memchr::memchr(delimiter, block);
            let piece = &block[..end.unwrap_or(block.len())];
            if piece.len() + partial.len() > MAX_LENGTH {
                return false;
            }
            partial.extend_from_slice(piece);
            let Some(end) = end else {
                return true;
            };
            if !self.take(partial) {
                return false;
            }
            partial.clear();
            begin = end + 1;
        }
        let runs = Self::DISTINCT || self.index.grouped;
        if runs {
            begin += self.advance(&block[begin..]);
        } else if let Some(n) = self.interleaved(&block[begin..]) {
            begin += n;
        } else {
            return false;
        }
        let mut misses = 0;
        while let Some(delta) = memchr::memchr(delimiter, &block[begin..]) {
            let end = begin + delta;
            let predicted = self.next;
            if delta > MAX_LENGTH || !self.take(&block[begin..end]) {
                return false;
            }
            begin = end + 1;
            // A confirmed prediction suggests a run. Arbitrary permutations
            // should not pay for another random offset lookup per record.
            if runs && (self.next == predicted + 1 || (!Self::DISTINCT && self.next == predicted)) {
                begin += self.advance(&block[begin..]);
                misses = 0;
            } else if Self::DISTINCT && self.next + 1 == predicted {
                begin += self.descending(&block[begin..]);
                misses = 0;
            } else if self.index.unique.len() >= MIN_BATCH_KEYS {
                // Keep small, hot tables on the scalar path. Wait for
                // three misses to avoid breaking apart reordered runs.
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
        if rest.len() > MAX_LENGTH {
            return false;
        }
        partial.extend_from_slice(rest);
        true
    }
    // No count can be overdrawn. Consuming exactly total records
    // therefore proves all counts reached zero, including duplicates.
    fn complete(&self, actual: u64) -> bool {
        self.matched == self.index.total && actual == self.bytes
    }

    fn compare(mut self, data: &[u8], deadline: Instant) -> io::Result<Option<usize>> {
        let mut partial = Vec::new();
        for chunk in data.chunks(1 << 20) {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if !self.consume(chunk, &mut partial) {
                return Ok(Some(self.bytes as usize));
            }
        }
        Ok((!self.complete(data.len() as u64)).then_some(self.bytes as usize))
    }

    async fn read_stream(
        mut self,
        mut pipe: impl tokio::io::AsyncRead + Unpin,
    ) -> io::Result<Comparison> {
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
            if !self.consume(&block[..n], &mut partial) {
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
        let complete = self.complete(actual);
        Ok(Comparison {
            expected_bytes: self.index.len(),
            actual_bytes: actual,
            first_difference: (!complete).then_some(self.bytes + 1),
            byte_checks: None,
            records: Some(Summary {
                separator: self.index.separator,
                expected: self.index.total,
                matched: self.matched,
            }),
        })
    }
}

#[cfg(test)]
mod tests;
