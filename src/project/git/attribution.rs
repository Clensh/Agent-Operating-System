//! Git's blame format contains personal details, subjects and previous paths.
//! Emit only the commit, original line and timestamp for each requested line.
use super::git;
use crate::project::{Index, files};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

impl Index {
    pub(crate) fn line_history(
        &self,
        root: &Path,
        path: &str,
        start: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Value> {
        let (source, sha) = self.verified_text(path, expected)?;
        let count = source.lines().count();
        ensure!((1..=count).contains(&start), "line is outside the file");
        let end = (start + limit.clamp(1, 80) - 1).min(count);
        let range = format!("{start},{end}");
        let bytes = git(
            root,
            &[
                "--literal-pathspecs",
                "blame",
                "--no-textconv",
                "--line-porcelain",
                "-L",
                &range,
                "--",
                path,
            ],
            2 * 1024 * 1024,
        )?;
        let report = std::str::from_utf8(&bytes).context("blame contains non-UTF-8 data")?;
        let mut records = report.lines();
        let mut lines = Vec::new();
        for (i, text) in source.lines().enumerate().take(end).skip(start - 1) {
            let header = records.next().context("missing blame header")?;
            let mut fields = header.split_ascii_whitespace();
            let oid = fields.next().context("missing revision")?;
            ensure!(
                matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()),
                "malformed revision"
            );
            let original = fields
                .next()
                .context("missing original line")?
                .parse::<usize>()?;
            let line = fields.next().context("missing line")?.parse::<usize>()?;
            ensure!(line == i + 1, "blame lines changed");
            let mut timestamp = None;
            loop {
                let field = records.next().context("truncated blame")?;
                if let Some(body) = field.strip_prefix('\t') {
                    ensure!(
                        body == text,
                        "source and Git line differ, refresh or check Git filters"
                    );
                    break;
                }
                if let Some(value) = field.strip_prefix("committer-time ") {
                    timestamp = Some(value.parse::<i64>()?);
                }
            }
            let committed = oid.bytes().any(|b| b != b'0');
            lines.push(json!({"line":line,"revision":committed.then_some(oid),
                "original_line":committed.then_some(original),"timestamp":timestamp.filter(|_|committed)}));
        }
        ensure!(records.next().is_none(), "unexpected blame lines");
        ensure!(
            self.matches_root(root) && files::read_text(&self.root, path)? == source,
            "file changed during blame"
        );
        Ok(json!({"path":path,"sha256":sha,"lines":lines,"next":(end<count).then_some(end+1)}))
    }
}
