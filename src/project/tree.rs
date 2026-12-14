//! Page directly through the sorted inventory. A large subtree takes one
//! binary search to skip and never needs to be expanded into memory.
use super::{Index, visible_path};
use anyhow::{Result, ensure};
use serde::Serialize;

#[derive(Serialize)]
pub struct Entry {
    pub path: String,
    pub directory: bool,
    pub files: usize,
}

#[derive(Serialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub next: Option<String>,
    pub files: usize,
}

impl Index {
    /// Limit a query to one sorted interval without copying the inventory.
    pub(super) fn subtree(&self, directory: &str) -> Result<(String, &[String])> {
        let prefix = match directory {
            "" | "." => String::new(),
            path => {
                let name = path.strip_suffix('/').unwrap_or(path);
                ensure!(visible_path(name), "invalid directory");
                format!("{name}/")
            }
        };
        let start = self.paths.partition_point(|p| p < &prefix);
        let all = &self.paths[start..];
        let files = all.partition_point(|p| p.starts_with(&prefix));
        let paths = &all[..files];
        ensure!(
            files != 0 || prefix.is_empty(),
            "directory not in inventory"
        );
        Ok((prefix, paths))
    }

    pub fn tree(&self, directory: &str, cursor: Option<&str>, limit: usize) -> Result<Page> {
        let (prefix, paths) = self.subtree(directory)?;
        let files = paths.len();
        let mut i = match cursor {
            None => 0,
            Some(key) => {
                ensure!(
                    key.starts_with(&prefix) && visible_path(key),
                    "cursor out of scope"
                );
                let pos = paths.partition_point(|p| p.as_str() < key);
                ensure!(
                    paths.get(pos).is_some_and(|p| p == key),
                    "stale cursor, start over"
                );
                pos
            }
        };
        let mut entries = Vec::new();
        while i < files && entries.len() < limit.clamp(1, 80) {
            let item = &paths[i];
            let sub = &item[prefix.len()..];
            let entry = if let Some((name, _)) = sub.split_once('/') {
                let path = format!("{prefix}{name}");
                let slash = format!("{path}/");
                ensure!(
                    i == 0 || !paths[i - 1].starts_with(&slash),
                    "cursor inside a subtree"
                );
                let files = paths[i..].partition_point(|p| p.starts_with(&slash));
                Entry {
                    path,
                    directory: true,
                    files,
                }
            } else {
                Entry {
                    path: item.clone(),
                    directory: false,
                    files: 1,
                }
            };
            i += entry.files;
            entries.push(entry);
        }
        Ok(Page {
            entries,
            next: paths.get(i).cloned(),
            files,
        })
    }
}
