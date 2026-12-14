//! Local read-only evidence for handoff between agents. No command output,
//! source text, cross-project lookups or permission to schedule work.
use super::{Store, verification};
use crate::system::Paths;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::Path;

pub fn evidence(paths: &Paths, root: &Path) -> Result<Value> {
    let name = super::workspace(paths, root)?;
    let store = Store::attach(&paths.database(), false).context("workstation queue unavailable")?;
    let latest = store.latest_tests(&name)?;
    let current = verification::observe(root);
    let digest = current.as_ref().and_then(|value| value.sha256.as_deref());
    let tests: Vec<_> = latest
        .into_iter()
        .map(|job| {
            let matches = digest
                .zip(job.verified_sha256.as_deref())
                .map(|(a, b)| a == b);
            json!({"id":job.id,"task":job.task,"state":job.state,"created":job.created,
            "ended":job.ended,"elapsed_ms":job.elapsed_ms,
            "verified_sha256":job.verified_sha256,"matches_current":matches})
        })
        .collect();
    Ok(json!({"current":current, "tests":tests}))
}
