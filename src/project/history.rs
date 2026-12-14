use super::{Git, files, git::git};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct Commit {
    pub oid: String,
    pub timestamp: i64,
    pub subject: String,
}

impl Git {
    pub fn history(&self, root: &Path, file: Option<&str>, count: usize) -> Result<Vec<Commit>> {
        let limit = format!("-n{}", count.clamp(1, 40));
        let mut args = vec![
            "--literal-pathspecs",
            "log",
            "-z",
            "--no-show-signature",
            "--no-decorate",
            "--format=%H%x00%ct%x00%s",
            &limit,
            "--",
        ];
        if let Some(path) = file {
            ensure!(files::visible_path(path), "path excluded");
            args.push(path);
        }
        let bytes = git(root, &args, 512 * 1024)?;
        let mut records = bytes.split(|&v| v == 0);
        let mut commits = Vec::new();
        while let Some(oid) = records.next().filter(|v| !v.is_empty()) {
            let timestamp = std::str::from_utf8(records.next().unwrap_or_default())?.parse()?;
            let subject = String::from_utf8_lossy(records.next().unwrap_or_default())
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect();
            commits.push(Commit {
                oid: std::str::from_utf8(oid)?.to_string(),
                timestamp,
                subject,
            });
        }
        Ok(commits)
    }
}
