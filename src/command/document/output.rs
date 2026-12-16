//! Collect a single bounded output. Keep the CPU comparison separate from
//! pipe draining. A closed pipe has no reason to consume the post-exit grace
//! period while a small CPU allocation is checking a large document.
use super::Plan;
use crate::command::compare::{Comparison, Receipt, drain};
use std::{io, sync::Arc, time::Instant};
use tokio::io::AsyncReadExt;

impl Plan {
    pub(in crate::command) async fn collect(
        self: Arc<Self>,
        mut pipe: tokio::process::ChildStdout,
    ) -> io::Result<Receipt> {
        #[cfg(target_os = "linux")]
        if self.text.len() > 64 << 10 {
            crate::command::pipe::enlarge(&pipe, self.text.len().min(512 << 10));
        }
        let mut data = Vec::new();
        data.try_reserve_exact(self.limit)
            .map_err(io::Error::other)?;
        let mut take = (&mut pipe).take(self.limit as u64);
        let mut slice = 0;
        while data.len() < self.limit {
            let n = take.read_buf(&mut data).await?;
            if n == 0 {
                break;
            }
            slice += n;
            if slice >= 1 << 20 {
                tokio::task::yield_now().await;
                slice = 0;
            }
        }
        if data.len() == self.limit && pipe.read(&mut [0]).await? != 0 {
            // The producer has exceeded the limit. Reuse its rejected bytes
            // to drain the pipe so its exit status and cleanup still count.
            let extra = drain(&mut pipe, &mut data[..256 << 10]).await?;
            return Ok(Receipt::Ready(self.result(
                (self.limit as u64 + 1).saturating_add(extra),
                Some(self.limit),
            )));
        }
        Ok(Receipt::Document(self, data))
    }

    fn result(&self, actual: u64, mismatch: Option<usize>) -> Comparison {
        Comparison {
            expected_bytes: self.text.len() as u64,
            actual_bytes: actual,
            first_difference: mismatch.map(|at| at as u64 + 1),
            records: None,
            byte_checks: None,
        }
    }

    pub(in crate::command) fn check(&self, data: &[u8], deadline: Instant) -> Option<Comparison> {
        let mismatch = self.compare(data, deadline).err();
        (Instant::now() < deadline).then(|| self.result(data.len() as u64, mismatch))
    }
}
