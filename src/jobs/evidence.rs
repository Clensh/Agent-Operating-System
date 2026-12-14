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

/// Resolve a job under the active checkout before reading any stored text.
/// Only parsed, project-local locations may cross the tool boundary.
pub(crate) fn diagnostics(
    root: &Path,
    index: &crate::project::Index,
    id: &str,
    limit: usize,
) -> Result<Value> {
    let paths = Paths::from_env();
    let name = super::workspace(&paths, root)?;
    let store = Store::attach(&paths.database(), false).context("workstation queue unavailable")?;
    let job = super::cli::lookup(&store, &name, id)?;
    let output = job.output.as_deref().context("job has no retained log")?;
    let mut data = index.diagnostics(root, output, limit)?;
    let expected = job.expected_sha256.or(job.verified_sha256);
    let same = expected.and_then(|hash| Some(hash == verification::observe(root)?.sha256?));
    data["job"] = json!({"id":job.id,"task":job.task,"state":job.state,"matches_requested_inputs":same,
        "log_clipped":output.contains("[output truncated]")});
    Ok(data)
}
