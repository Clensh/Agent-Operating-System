//! Record what was actually tested. Endpoints cannot see ignored inputs,
//! toolchain changes or modifications reverted before the second observation.
use crate::project::{Fingerprint, Git};
use anyhow::{Result, ensure};
use std::path::Path;

#[derive(Debug)]
pub struct Report {
    pub ok: bool,
    pub output: String,
    pub(super) verified: Option<String>,
    pub(super) elapsed_ms: Option<u32>,
    pub(super) pipeline: Option<serde_json::Value>,
    pub(super) usage: Option<serde_json::Value>,
}

impl Report {
    pub fn new(ok: bool, output: impl Into<String>) -> Self {
        Self {
            ok,
            output: output.into(),
            verified: None,
            elapsed_ms: None,
            pipeline: None,
            usage: None,
        }
    }
}

pub(super) fn observe(root: &Path) -> Option<Fingerprint> {
    Git.fingerprint(root).ok()
}

pub(super) fn validate(expected: Option<&str>, observed: Option<&Fingerprint>) -> Result<()> {
    if let Some(expected) = expected {
        ensure!(
            observed.and_then(|fp| fp.sha256.as_deref()) == Some(expected),
            "Tests did not start. The requested Git fingerprint changed or cannot be verified."
        );
    }
    Ok(())
}

pub(super) fn compare(
    before: Option<Fingerprint>,
    after: Option<Fingerprint>,
    guarded: bool,
    log: String,
) -> Report {
    if let (Some(a), Some(b)) = (before, after) {
        let hashes = a.sha256.zip(b.sha256);
        if a.revision != b.revision
            || a.changes != b.changes
            || hashes.as_ref().is_some_and(|(x, y)| x != y)
        {
            return Report::new(
                false,
                format!(
                    "Git-visible inputs changed during testing. The command succeeded. Run the tests again on the intended checkout.\n{log}"
                ),
            );
        }
        if let Some((digest, _)) = hashes {
            let revision = a.revision.as_deref().unwrap_or("initial worktree");
            return Report {
                ok: true,
                output: format!(
                    "Git fingerprints matched before and after the tests.\nRevision {revision}\nSHA-256 {digest}\n{log}"
                ),
                verified: Some(digest),
                elapsed_ms: None,
                pipeline: None,
                usage: None,
            };
        }
    }
    Report::new(
        !guarded,
        format!(
            "Tests finished. Git inputs could not be fully compared. Check the working tree before relying on this result.\n{log}"
        ),
    )
}
