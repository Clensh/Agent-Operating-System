//! A backend supplies paths in its native order, without Git's wire format.
//! Every implementation uses the same visibility and memory limits.
use super::files;
use anyhow::{Result, ensure};
use serde::Serialize;
use std::path::Path;

#[derive(Default, Debug, Serialize)]
pub struct Changes {
    pub revision: Option<String>,
    pub branch: Option<String>,
    pub staged: usize,
    pub modified: usize,
    pub conflicts: usize,
    pub submodules: usize,
    pub untracked: usize,
    pub ahead: u32,
    pub behind: u32,
    pub paths: Vec<String>,
    pub omitted: usize,
}

/// The native backend owns repository semantics. No external service or forge
/// account is required to provide a read-only workspace implementation.
pub trait VersionControl {
    fn inventory(&self, root: &Path, out: &mut Inventory) -> Result<()>;
    fn changes(&self, root: &Path) -> Result<Changes>;
}

#[derive(Default)]
pub struct Inventory {
    pub(super) paths: Vec<String>,
    pub(super) excluded: usize,
    bytes: usize,
}

impl Inventory {
    pub fn exclude(&mut self) {
        self.excluded += 1;
    }

    pub fn add(&mut self, raw: &[u8]) -> Result<()> {
        self.bytes = self.bytes.saturating_add(raw.len() + 1);
        ensure!(
            self.bytes <= 32 * 1024 * 1024,
            "inventory exceeds memory budget"
        );
        if let Ok(path) = std::str::from_utf8(raw)
            && files::visible_path(path)
        {
            ensure!(
                self.paths.len() < 250_000,
                "project exceeds index budget, narrow the root"
            );
            self.paths.push(path.to_owned());
        } else {
            self.exclude();
        }
        Ok(())
    }
}
