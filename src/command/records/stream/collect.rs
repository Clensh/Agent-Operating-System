//! Interleaved keys can use a whole-buffer proof when the data and the
//! fallback counters together fit in the original per-stream reservation.
use super::{Comparison, Index, Summary};
use crate::command::compare::{Receipt, bounded, drain};
use std::{io, sync::Arc, time::Instant};
use tokio::io::AsyncReadExt;

impl Index {
    fn fits(&self) -> bool {
        !self.grouped
            && self.text.len() >= 64 << 10
            && self.text.len() + self.counts.len() * 4 + (512 << 10)
                <= (super::super::STREAM_MIB as usize) << 20
            && super::super::groups(&self.text[..4096], self.separator.byte(), true)
                .take(16)
                .map(|(_, _, n)| n)
                .sum::<u32>()
                < 32
    }

    // These are hints about the cost of each route. They never decide
    // equality. A shuffled input can immediately use incremental counting.
    fn aligned_sample(&self, sample: &[u8]) -> bool {
        use super::super::{Slot, groups};
        use crate::command::bytes::difference;
        const WINDOW: usize = 1024;
        if sample.len() < 4 * WINDOW
            || difference(&self.text[..WINDOW], &sample[..WINDOW]).is_none()
        {
            return true;
        }
        let d = self.separator.byte();
        for (start, end, _) in groups(sample, d, true).take(3) {
            let Slot::Match(slot) = self.find(&sample[start..end]) else {
                return false;
            };
            let at = self.unique[slot] as usize;
            if let Some(piece) = sample.get(start..start + WINDOW)
                && let Some(record) = self.text.get(at..at + WINDOW)
                && difference(piece, record).is_none()
            {
                return true;
            }
        }
        false
    }

    pub(in crate::command) async fn collect(
        self: Arc<Self>,
        mut pipe: impl tokio::io::AsyncRead + Unpin,
    ) -> io::Result<Receipt> {
        if !self.fits() {
            return self.check(pipe).await.map(Receipt::Ready);
        }
        let mut data = bounded(&mut pipe, Vec::new(), 16 << 10).await?;
        if !self.aligned_sample(&data) {
            return self
                .check(data.as_slice().chain(pipe))
                .await
                .map(Receipt::Ready);
        }
        if data.len() == 16 << 10 {
            data = bounded(&mut pipe, data, self.text.len()).await?;
        }
        let mut actual = data.len() as u64;
        if data.len() == self.text.len() && pipe.read(&mut [0]).await? != 0 {
            // Every valid prefix consumes its exact number of reference bytes.
            // No later byte can make an unfinished or excess record valid.
            let extra = drain(&mut pipe, &mut vec![0; 128 << 10]).await?;
            actual = actual.saturating_add(1).saturating_add(extra);
        }
        Ok(Receipt::Records(self, data, actual))
    }

    pub(in crate::command) fn finish(
        &self,
        data: &[u8],
        actual: u64,
        deadline: Instant,
    ) -> io::Result<Option<Comparison>> {
        let mismatch = match self.check_bytes(data, deadline) {
            Ok(offset) => offset,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Ok(None),
            Err(e) => return Err(e),
        };
        let matched = mismatch.map_or(self.total, |at| {
            memchr::memchr_iter(self.separator.byte(), &data[..at]).count()
        });
        if Instant::now() >= deadline {
            return Ok(None);
        }
        Ok(Some(Comparison {
            expected_bytes: self.len(),
            actual_bytes: actual,
            first_difference: mismatch
                .map(|at| at as u64 + 1)
                .or_else(|| (actual != self.len()).then_some(self.len() + 1)),
            byte_checks: None,
            records: Some(Summary {
                separator: self.separator,
                expected: self.total,
                matched,
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::records::Separator;
    use std::time::Duration;

    #[tokio::test]
    async fn bounded_receipts_preserve_offsets_and_drain_excess_bytes() {
        let end = Instant::now() + Duration::from_secs(8);
        let gold = b"abc\ntwo\nabc\none\n".repeat(9000);
        let index = Arc::new(Index::build(gold.clone(), Separator::Lf, end).unwrap());
        for tail in [b"".as_slice(), b"x", b"xx\n", &b"\n".repeat(270000)] {
            for cut in [gold.len(), gold.len() - 1, gold.len() - 4, 17] {
                let bytes = [&gold[..cut], tail].concat();
                let ready = index.clone().collect(bytes.as_slice()).await.unwrap();
                let buffered = matches!(ready, crate::command::compare::Receipt::Records(..));
                // An early short cut followed by unrelated large output switches
                // to streaming. Both routes must still account for every byte.
                assert_eq!(buffered, cut != 17 || tail.len() < 4096);
                let checked = ready.finish(end).await.unwrap().unwrap();
                let streaming = index.check(bytes.as_slice()).await.unwrap();
                assert_eq!(
                    serde_json::to_value(checked).unwrap(),
                    serde_json::to_value(streaming).unwrap()
                );
            }
        }
        let ready = index.clone().collect(gold.as_slice()).await.unwrap();
        assert!(ready.finish(Instant::now()).await.unwrap().is_none());
    }
}
