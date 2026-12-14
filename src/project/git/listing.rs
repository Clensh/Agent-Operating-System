//! Consume ls-files as Git produces it. No second in-memory copy of the
//! entire checkout. A partial response is discarded on any process error.
use super::{Git, Inventory, inspection};
use crate::project::{process, visible_path};
use anyhow::{Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};

struct Listing<'a> {
    out: &'a mut Inventory,
    tail: Vec<u8>,
    filter: Option<&'a [&'a str]>,
}

impl Listing<'_> {
    fn chunk(&mut self, data: &[u8]) -> Result<()> {
        let mut start = 0;
        for stop in memchr::memchr_iter(0, data) {
            let item = &data[start..stop];
            let entry = if self.tail.is_empty() {
                item
            } else {
                self.tail.extend_from_slice(item);
                &self.tail
            };
            ensure!(
                entry.len() >= 3 && entry[1] == b' ',
                "invalid inventory record"
            );
            // S is the skip-worktree bit, used by Git sparse checkouts.
            if entry[0] == b'S' {
                self.out.exclude();
            } else if self
                .filter
                .is_none_or(|paths| paths.iter().any(|p| p.as_bytes() == &entry[2..]))
            {
                self.out.add(&entry[2..])?;
            }
            self.tail.clear();
            start = stop + 1;
        }
        self.tail.extend_from_slice(&data[start..]);
        ensure!(self.tail.len() <= 64 * 1024, "oversized inventory record");
        Ok(())
    }
}

impl Git {
    pub(in crate::project) fn list(
        root: &Path,
        paths: Option<&[&str]>,
        out: &mut Inventory,
    ) -> Result<()> {
        let mut cmd = inspection(root);
        cmd.args([
            "--literal-pathspecs",
            "ls-files",
            "-t",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ]);
        let limit = if let Some(paths) = paths {
            ensure!(
                paths.iter().all(|p| visible_path(p) && p.len() <= 4096),
                "invalid path"
            );
            if paths.is_empty() {
                return Ok(());
            }
            cmd.args(paths);
            // Bound directory expansion, allowing all conflict stages.
            paths.len().clamp(1, 16) * 64 * 1024
        } else {
            33 * 1024 * 1024
        };
        let mut listing = Listing {
            out,
            tail: vec![],
            filter: paths,
        };
        let status = process::stream(
            &mut cmd,
            Stdio::null(),
            limit,
            Duration::from_secs(8),
            |bytes| listing.chunk(bytes),
        )?;
        ensure!(
            status.success() && listing.tail.is_empty(),
            "Git could not inspect this working tree"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_records_filter_sparse_and_private_names_across_all_boundaries() {
        let records = b"H a\x00S sparse/name\x00H .env\x00? foo \xc3\xa8\x00M z\x00";
        for size in 1..=records.len() {
            let mut out = Inventory::default();
            let mut listing = Listing {
                out: &mut out,
                tail: vec![],
                filter: None,
            };
            for chunk in records.chunks(size) {
                listing.chunk(chunk).unwrap();
            }
            assert!(listing.tail.is_empty());
            assert_eq!(out.paths, ["a", "foo è", "z"]);
            assert_eq!(out.excluded, 2);
        }
    }
}
