//! Pages refer to a single file version. Bound both the number of lines
//! and the width of each line without hiding truncation from the caller.
use super::{Index, files};
use anyhow::{Result, ensure};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Excerpt {
    pub path: String,
    pub sha256: String,
    pub start: usize,
    pub lines: Vec<String>,
    pub next: Option<usize>,
    pub truncated_lines: Vec<usize>,
}

impl Index {
    pub fn excerpt(&self, path: &str, first: usize, count: usize) -> Result<Vec<String>> {
        self.checked_excerpt(path, first, count, None)
    }

    pub fn checked_excerpt(
        &self,
        path: &str,
        first: usize,
        count: usize,
        expected: Option<&str>,
    ) -> Result<Vec<String>> {
        Ok(self.page(path, first, count, expected)?.lines)
    }

    pub fn page(
        &self,
        path: &str,
        first: usize,
        count: usize,
        expected: Option<&str>,
    ) -> Result<Excerpt> {
        ensure!(self.contains(path), "file is not in project inventory");
        let text = files::read_text(&self.root, path)?;
        let sha256 = files::digest(&text);
        if let Some(expected) = expected {
            ensure!(
                sha256 == expected,
                "file changed, refresh file_context before editing"
            );
        }
        let start = first.max(1);
        let mut source = text.lines().skip(start - 1);
        let mut truncated_lines = vec![];
        let lines: Vec<String> = source
            .by_ref()
            .take(count.clamp(1, 100))
            .enumerate()
            .map(|(i, line)| {
                let mut chars = line.chars();
                let head = chars.by_ref().take(400).collect();
                if chars.next().is_some() {
                    truncated_lines.push(start + i);
                }
                head
            })
            .collect();
        let next = source.next().map(|_| start + lines.len());
        Ok(Excerpt {
            path: path.into(),
            sha256,
            start,
            lines,
            next,
            truncated_lines,
        })
    }
}
