//! A bounded observation of Git-visible inputs. Never hash an unrestricted
//! directory tree or claim that ignored build inputs are reproducible.
use super::{Git, files, git::git};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

const MAX_CHANGED: usize = 512;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct Fingerprint {
    pub revision: Option<String>,
    pub changes: usize,
    pub unverified: usize,
    pub sha256: Option<String>,
}

/// Git status v2 with rename detection disabled. The record carries the
/// staged blob and modes. The working file still needs a content digest.
fn changed_file(record: &str) -> Option<(&str, bool)> {
    if let Some(path) = record.strip_prefix("? ") {
        return Some((path, true));
    }
    let mut fields = record.splitn(9, ' ');
    if fields.next()? != "1" || fields.nth(1)? != "N..." {
        return None; // Conflict, dirty submodule or unknown format.
    }
    let working_mode = fields.nth(2)?;
    Some((fields.nth(2)?, working_mode != "000000"))
}

impl Git {
    pub fn fingerprint(&self, root: &Path) -> Result<Fingerprint> {
        self.observe(root, |_, _| {})
    }

    pub(super) fn observe(
        &self,
        root: &Path,
        mut on_change: impl FnMut(&str, bool),
    ) -> Result<Fingerprint> {
        ensure!(
            root.join(".git").exists(),
            "run from the Git working tree root"
        );
        let dir = files::directory(root)?;
        let status = git(
            root,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                // The digest needs branch.oid and dirty records only. Leave
                // upstream traversal to the separate Git state query.
                "--no-ahead-behind",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
            2 * 1024 * 1024,
        )?;
        let records = || status.split(|&v| v == 0).filter(|r| !r.is_empty());
        let header = records()
            .find(|r| r.starts_with(b"# branch.oid "))
            .context("missing Git revision")?;
        let revision = &header[b"# branch.oid ".len()..];
        let revision = std::str::from_utf8(revision)?;
        ensure!(
            revision == "(initial)"
                || (matches!(revision.len(), 40 | 64)
                    && revision.bytes().all(|v| v.is_ascii_hexdigit())),
            "invalid Git revision"
        );
        let mut hash = Sha256::new();
        hash.update(b"agent-os/git/v1\0");
        hash.update(header);
        let mut buf = Vec::new();
        let (mut changes, mut unverified, mut bytes) = (0, 0, 0);
        // Git does not promise a stable ordering of status records.
        let mut dirty: Vec<_> = records().filter(|r| !r.starts_with(b"# ")).collect();
        if dirty.len() > MAX_CHANGED {
            return Ok(Fingerprint {
                revision: (revision != "(initial)").then(|| revision.to_owned()),
                changes: dirty.len(),
                unverified: dirty.len(),
                sha256: None,
            });
        }
        dirty.sort_unstable();
        for raw in dirty {
            changes += 1;
            let file = std::str::from_utf8(raw).ok().and_then(changed_file);
            let Some((path, present)) = file else {
                unverified += 1;
                continue;
            };
            if bytes >= MAX_BYTES || !files::visible_path(path) {
                unverified += 1;
                continue;
            }
            on_change(path, present);
            hash.update([0]);
            hash.update(raw);
            hash.update([0]);
            if present {
                let Ok(executable) = files::read_data(&dir, path, &mut buf) else {
                    unverified += 1;
                    continue;
                };
                bytes += buf.len();
                if bytes > MAX_BYTES {
                    unverified += 1;
                    continue;
                }
                hash.update([u8::from(executable)]);
                hash.update((buf.len() as u64).to_le_bytes());
                hash.update(&buf);
            }
        }
        Ok(Fingerprint {
            revision: (revision != "(initial)").then(|| revision.to_owned()),
            changes,
            unverified,
            sha256: (unverified == 0).then(|| format!("{:x}", hash.finalize())),
        })
    }
}
