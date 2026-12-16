//! A prepared assertion belongs to its caller. The pipe and C interfaces
//! use the same parsers, byte offsets and per-comparison time limit.
#[cfg(any(test, feature = "json-sdk"))]
mod abi;
mod reductions;
mod session;
mod stream;
use super::{
    document::Plan,
    records::{Index, Separator},
};
use anyhow::{Result, bail, ensure};
pub(crate) use session::session;
use std::time::{Duration, Instant};
pub(crate) use stream::{ByteRules, Stream};

pub(crate) const MAX_MIB: u64 = 16;
pub(super) const MIB: usize = 1 << 20;
const WINDOW: Duration = Duration::from_secs(60);

enum Reference {
    Json(Plan),
    Records(Index),
}

impl Reference {
    fn build(data: Vec<u8>, max_mib: u64, separator: Option<Separator>) -> Result<Self> {
        ensure!(
            (1..=MAX_MIB).contains(&max_mib) && data.len() <= max_mib as usize * MIB,
            "reference exceeds max_mib"
        );
        let deadline = Instant::now() + WINDOW;
        let reference = match separator {
            Some(sep) => Self::Records(Index::build(data, sep, deadline)?),
            None => Self::Json(Plan::build(data, max_mib, deadline)?),
        };
        ensure!(Instant::now() < deadline, "reference setup timed out");
        Ok(reference)
    }

    fn sequence(&self, count: u32) -> Result<impl Iterator<Item = u32> + '_> {
        let Self::Json(plan) = self else {
            bail!("sequences require JSON")
        };
        plan.sequence(count)
    }

    // An ordinary mismatch is a one-based byte position. Resource and
    // protocol failures must never be treated as assertion results.
    fn check(&self, root: usize, actual: &[u8]) -> Result<usize> {
        let deadline = Instant::now() + WINDOW;
        let offset = match self {
            Self::Json(plan) => plan.compare_at(root, actual, deadline).err(),
            Self::Records(index) => index.check_bytes(actual, deadline)?,
        };
        ensure!(Instant::now() < deadline, "comparison timed out");
        Ok(offset.map_or(0, |i| i + 1))
    }
}
