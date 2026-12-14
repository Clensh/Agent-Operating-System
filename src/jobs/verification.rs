//! Detect a moving checkout even when Cargo exited successfully. Compare
//! endpoints only. The worker never modifies the index or retries a test.
use crate::project::{Fingerprint, Git};
use std::path::Path;

pub(super) fn observe(root: &Path) -> Option<Fingerprint> {
    Git.fingerprint(root).ok()
}

pub(super) fn compare(
    before: Option<Fingerprint>,
    after: Option<Fingerprint>,
    log: String,
) -> (bool, String) {
    if let (Some(a), Some(b)) = (before, after) {
        let hashes = a.sha256.zip(b.sha256);
        if a.revision != b.revision || hashes.as_ref().is_some_and(|(x, y)| x != y) {
            return (
                false,
                format!(
                    "Git-visible inputs changed during testing. Cargo succeeded. Run the tests again on the intended checkout.\n{log}"
                ),
            );
        }
        if let Some((digest, _)) = hashes {
            let revision = a.revision.as_deref().unwrap_or("initial worktree");
            return (
                true,
                format!(
                    "Git fingerprints matched before and after the tests.\nRevision {revision}\nSHA-256 {digest}\n{log}"
                ),
            );
        }
    }
    (
        true,
        format!(
            "Cargo succeeded. Git inputs could not be fully compared. Check the working tree before relying on this result.\n{log}"
        ),
    )
}
