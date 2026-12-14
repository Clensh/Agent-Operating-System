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
    room: Option<u64>,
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
            && self.visible(path)
        {
            ensure!(
                self.paths.len() < 250_000,
                "project exceeds index budget, narrow the root"
            );
            // Check memory only for nontrivial inventories. Account for
            // packed names, offsets, owned paths and allocator overhead.
            if self.bytes >= 512 * 1024 || self.paths.len() >= 4096 {
                let ceiling = self.room.get_or_insert_with(|| {
                    crate::system::Budget::local()
                        .command_memory_mib
                        .map_or(u64::MAX, |m| m.saturating_mul(1 << 20))
                });
                let projected = 2 * self.bytes + 64 * (self.paths.len() + 1);
                ensure!(
                    projected as u64 <= *ceiling,
                    "project exceeds current memory headroom, narrow the root or read individual files"
                );
            }
            self.paths.push(path.to_owned());
        } else {
            self.exclude();
        }
        Ok(())
    }

    fn visible(&self, path: &str) -> bool {
        if path.len() > 4096 {
            return false;
        }
        // Git emits runs of siblings. Only reuse the lexical decision for
        // an identical parent of a path already admitted into this inventory.
        // The filesystem lookup still verifies the entire path on every open.
        if let Some((parent, name)) = path.rsplit_once('/')
            && self
                .paths
                .last()
                .and_then(|prev| prev.rsplit_once('/'))
                .is_some_and(|(previous, _)| previous == parent)
        {
            return files::visible_path(name);
        }
        files::visible_path(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_paths_keep_the_full_visibility_policy() {
        let mut inventory = Inventory::default();
        for folder in [
            "src",
            "src/components",
            "src/.git",
            "src/..",
            "src/",
            "/src",
            "src/.ssh",
            "src2",
        ] {
            for name in [
                "valid.rs",
                "next.rs",
                "key.pem",
                ".env",
                "..",
                "",
                "a\\b",
                "foo\nbar",
                "nested/.aws/data",
                "Other.rs",
            ] {
                let path = format!("{folder}/{name}");
                let n = inventory.paths.len();
                inventory.add(path.as_bytes()).unwrap();
                assert_eq!(
                    inventory.paths.len() != n,
                    files::visible_path(&path),
                    "{path:?}"
                );
            }
        }
    }
}
