//! Workspace operations always start at a single canonical project root.
mod checkout;
mod context;
mod delta;
mod dependencies;
mod diagnostics;
mod duplicates;
mod edit;
mod excerpt;
pub(crate) mod files;
mod fingerprint;
mod git;
mod history;
mod index;
mod names;
mod outline;
mod packages;
mod planning;
mod prefetch;
mod process;
mod scan;
mod search;
pub(crate) mod storage;
mod trace;
mod tree;
mod vcs;
pub(crate) mod watch;

pub use checkout::{pull_request, worktree};
pub(crate) use dependencies::Impact;
pub(crate) use duplicates::Selection;
pub(crate) use edit::{MAX_EDITS, Overlay, proposed};
pub use edit::{edit_file, patch};
pub use excerpt::Excerpt;
pub use files::{read_text, visible_path};
pub use fingerprint::Fingerprint;
pub use git::Git;
pub(crate) use git::inspection;
pub use index::{Index, ProjectMap};
pub(crate) use prefetch::with_read_limit;
pub(crate) use scan::Query as ScanQuery;
pub(crate) use search::LineQuery;
pub use search::{Hits, Line, Search};
use std::path::{Path, PathBuf};
pub use trace::{MAX_FILES as TRACE_FILES, MAX_SYMBOLS as TRACE_SYMBOLS, Trace};
pub use vcs::{Changes, Inventory, VersionControl};

use anyhow::{Result, ensure};

/// Web clients choose a single, already present project by name. Never interpret
/// a URL segment as a root, a Git option or a relative traversal.
pub fn resolve(parent: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty()
            && !name.starts_with(['.', '-'])
            && !name.contains(['/', '\\'])
            && !name.chars().any(char::is_control),
        "invalid project name"
    );
    let parent = parent.canonicalize()?;
    let root = parent.join(name);
    ensure!(
        root.symlink_metadata()?.file_type().is_dir()
            && root.canonicalize()?.parent() == Some(&parent),
        "not a project directory"
    );
    Ok(root)
}
