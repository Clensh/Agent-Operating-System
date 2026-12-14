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

fn clipped(line: &str, number: usize, truncated: &mut Vec<usize>) -> String {
    if let Some((end, _)) = line.char_indices().nth(400) {
        truncated.push(number);
        line[..end].to_owned()
    } else {
        line.to_owned()
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Span {
    start: usize,
    end: Option<usize>,
}

impl Index {
    pub(super) fn verified_text(
        &self,
        path: &str,
        expected: Option<&str>,
    ) -> Result<(String, String)> {
        ensure!(self.contains(path), "file is not in project inventory");
        let text = files::read_text(&self.root, path)?;
        let sha = files::digest(&text);
        ensure!(
            expected.is_none_or(|s| s == sha),
            "file changed, refresh file_context before editing"
        );
        Ok((text, sha))
    }

    /// Merge requested lines before opening the file. The result is one
    /// ascending, nonduplicated set tied to one digest, even for overlapping spans.
    pub(crate) fn ranges(
        &self,
        path: &str,
        spans: Vec<Span>,
        expected: Option<&str>,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        ensure!((1..=16).contains(&spans.len()), "expected 1–16 line ranges");
        let mut wanted = std::collections::BTreeSet::new();
        for span in spans {
            let end = span.end.unwrap_or(span.start);
            ensure!(
                span.start > 0 && end >= span.start && end <= 1_000_000 && end - span.start < 80,
                "invalid range or more than 80 lines"
            );
            wanted.extend(span.start..=end);
            ensure!(wanted.len() <= 80, "more than 80 requested lines");
        }
        let (text, sha256) = self.verified_text(path, expected)?;
        let mut truncated = vec![];
        let mut lines = vec![];
        let mut input = text.lines();
        let mut previous = 0;
        for line in wanted {
            let body = input
                .nth(line - previous - 1)
                .ok_or_else(|| anyhow::anyhow!("line {line} is past the end of the file"))?;
            lines.push(json!({"line":line,"text":clipped(body,line,&mut truncated)}));
            previous = line;
        }
        Ok(json!({"path":path,"sha256":sha256,"lines":lines,"truncated_lines":truncated}))
    }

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
        let (text, sha256) = self.verified_text(path, expected)?;
        let start = first.max(1);
        let mut source = text.lines().skip(start - 1);
        let mut truncated_lines = vec![];
        let lines: Vec<String> = source
            .by_ref()
            .take(count.clamp(1, 100))
            .enumerate()
            .map(|(i, line)| clipped(line, start + i, &mut truncated_lines))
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
