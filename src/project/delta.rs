//! Review scope without sending source patches to a model. Git's NUL format
//! makes tabs, spaces and quoted paths unambiguous. Renames appear as removal
//! and addition, keeping both private-path filtering and counts explicit.
use super::{Git, git::git, visible_path};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
pub struct Delta {
    pub path: String,
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub binary: bool,
}

#[derive(Serialize, Default)]
pub struct Scope {
    pub files: Vec<Delta>,
    pub omitted: usize,
}

#[derive(Serialize)]
pub struct Review {
    pub staged: Scope,
    pub unstaged: Scope,
    pub includes_untracked: bool,
}

impl Git {
    pub fn review(&self, root: &Path, limit: usize) -> Result<Review> {
        let (staged, unstaged) = std::thread::scope(|scope| {
            let h = scope.spawn(|| stats(root, &["--cached"], limit));
            let unstaged = stats(root, &[], limit);
            (h.join().expect("git diff staged thread"), unstaged)
        });
        Ok(Review {
            staged: staged?,
            unstaged: unstaged?,
            includes_untracked: false,
        })
    }
}

pub(super) fn stats(root: &Path, revisions: &[&str], limit: usize) -> Result<Scope> {
    let mut args = vec![
        "diff",
        "--numstat",
        "-z",
        "--relative",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
    ];
    args.extend_from_slice(revisions);
    args.push("--");
    parse(&git(root, &args, 8 * 1024 * 1024)?, limit)
}

fn parse(data: &[u8], limit: usize) -> Result<Scope> {
    let mut scope = Scope::default();
    for record in data.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let mut fields = record.splitn(3, |b| *b == b'\t');
        let mut number = || -> Result<Option<u64>> {
            let field = fields.next().context("missing Git statistic")?;
            Ok(if field == b"-" {
                None
            } else {
                Some(std::str::from_utf8(field)?.parse()?)
            })
        };
        let added = number()?;
        let removed = number()?;
        ensure!(
            added.is_none() == removed.is_none(),
            "malformed Git statistics"
        );
        let name = fields.next().context("missing Git path")?;
        if let Ok(path) = std::str::from_utf8(name)
            && visible_path(path)
            && scope.files.len() < limit.clamp(1, 80)
        {
            scope.files.push(Delta {
                path: path.to_owned(),
                added,
                removed,
                binary: added.is_none(),
            });
        } else {
            scope.omitted += 1;
        }
    }
    Ok(scope)
}
