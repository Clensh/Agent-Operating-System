//! Check declared properties as a program writes stdout. The caller
//! still checks the process exit status, cancellation and deadline.
use super::{MAX_MIB, MIB, reductions::Checks};
use crate::command::compare::{self, ByteChecks, Comparison, Expected};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::process::ChildStdout;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ByteRules {
    length: u64,
    ops: String,
    equals: Vec<u64>,
}

#[derive(Clone)]
pub(crate) struct Stream {
    length: u64,
    checks: Checks,
    equals: Vec<u64>,
}

impl ByteRules {
    pub fn count(&self) -> usize {
        self.equals.len()
    }

    fn parse(&self) -> Result<Checks> {
        ensure!(
            self.length <= MAX_MIB * MIB as u64,
            "expected length exceeds {MAX_MIB} MiB"
        );
        let checks = Checks::parse(&self.ops)?;
        ensure!(
            checks.len() == self.count(),
            "provide one integer per byte operation"
        );
        Ok(checks)
    }

    pub fn validate(&self) -> Result<()> {
        self.parse().map(drop)
    }

    pub fn compile(&self) -> Result<Expected> {
        Ok(Expected::Checks(Box::new(Stream {
            length: self.length,
            checks: self.parse()?,
            equals: self.equals.clone(),
        })))
    }
}

impl Stream {
    pub(in crate::command) async fn check(
        mut self,
        mut pipe: ChildStdout,
    ) -> std::io::Result<Comparison> {
        #[cfg(target_os = "linux")]
        if self.length > 64 << 10 {
            crate::command::pipe::enlarge(&pipe, self.length.min(256 << 10) as usize);
        }
        let mut block = vec![0; self.length.clamp(8192, 64 << 10) as usize];
        let mut received = 0;
        let mut slice = 0;
        while received < self.length {
            let count = (self.length - received).min(block.len() as u64) as usize;
            // Coalesce short writes before selecting a vector or histogram scan.
            let n = compare::take(&mut pipe, &mut block[..count]).await?;
            if n == 0 {
                break;
            }
            self.checks.extend(&block[..n], received as usize);
            received += n as u64;
            // Keep the worker responsive even with 32 scans of a hot pipe.
            slice += n * self.checks.len();
            if slice >= 1 << 20 {
                tokio::task::yield_now().await;
                slice = 0;
            }
        }
        // Keep draining oversized stdout. An early close could turn a
        // normal exit into a broken pipe and hide the original diagnosis.
        let actual = received.saturating_add(compare::drain(&mut pipe, &mut block).await?);
        let first_difference = (self.length != actual).then_some(self.length.min(actual) + 1);
        let first_failure = if first_difference.is_none() {
            self.checks
                .values()
                .zip(&self.equals)
                .position(|(v, &wanted)| v != wanted)
                .map(|i| i + 1)
        } else {
            None
        };
        Ok(Comparison {
            expected_bytes: self.length,
            actual_bytes: actual,
            first_difference,
            records: None,
            byte_checks: Some(ByteChecks {
                count: self.checks.len(),
                first_failure,
            }),
        })
    }
}
