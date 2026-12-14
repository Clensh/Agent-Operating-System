//! Convert bounded diagnostic output into deduplicated source locations.
//! Never reflect the original log or an arbitrary path into the response.
mod parse;
use super::{Index, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Serialize)]
struct Diagnostic {
    path: String,
    line: usize,
    column: Option<usize>,
    kind: &'static str,
    occurrences: usize,
    source: Option<String>,
    clipped: bool,
    sha256: Option<String>,
}

fn relative<'a>(root: &Path, path: &'a str) -> Option<&'a str> {
    let name = Path::new(path);
    let local = if name.is_absolute() {
        name.strip_prefix(root).ok()?.to_str()?
    } else {
        path.strip_prefix("./").unwrap_or(path)
    };
    files::visible_path(local).then_some(local)
}

impl Index {
    pub(crate) fn diagnostics(&self, root: &Path, log: &str, limit: usize) -> Result<Value> {
        ensure!(log.len() <= 96 * 1024, "diagnostic input exceeds 96 KiB");
        let mut rows = Vec::<Diagnostic>::new();
        let mut header = None;
        let mut omitted = 0;
        let mut ignored = 0;
        let mut by_path = BTreeMap::<String, Vec<usize>>::new();
        for (i, raw) in log.lines().enumerate() {
            if raw.len() > 4096 {
                ignored += 1;
                continue;
            }
            let cleaned = parse::clean(raw.trim());
            let text = cleaned.trim();
            let severity = parse::severity(text);
            let Some(frame) = parse::parse(text) else {
                if let Some(level) = severity {
                    header = Some((i, level));
                }
                continue;
            };
            let Some(path) = relative(root, frame.path).filter(|p| self.contains(p)) else {
                ignored += 1;
                continue;
            };
            let prior = header
                .take()
                .filter(|(at, _)| i - at <= 3)
                .map(|(_, level)| level);
            let kind = severity.or(prior).unwrap_or(frame.style);
            if let Some(row) = rows.iter_mut().find(|row| {
                row.path == path
                    && row.line == frame.line
                    && row.column == frame.column
                    && row.kind == kind
            }) {
                row.occurrences += 1;
                continue;
            }
            if rows.len() >= limit.min(32) {
                omitted += 1;
                continue;
            }
            by_path.entry(path.to_owned()).or_default().push(rows.len());
            rows.push(Diagnostic {
                path: path.into(),
                line: frame.line,
                column: frame.column,
                kind,
                occurrences: 1,
                source: None,
                clipped: false,
                sha256: None,
            });
        }
        let mut unavailable = 0;
        for (path, mut indices) in by_path {
            let Ok(body) = files::read_text(&self.root, &path) else {
                unavailable += indices.len();
                continue;
            };
            let sha = files::digest(&body);
            indices.sort_unstable_by_key(|&i| rows[i].line);
            let mut lines = body.lines().enumerate().peekable();
            for i in indices {
                let row = &mut rows[i];
                while lines.next_if(|(n, _)| *n + 1 < row.line).is_some() {}
                let Some((_, line)) = lines.peek() else {
                    unavailable += 1;
                    continue;
                };
                let source: String = line.chars().take(240).collect();
                row.clipped = source.len() < line.len();
                row.source = Some(source);
                row.sha256 = Some(sha.clone());
            }
        }
        Ok(
            json!({"locations":rows,"ignored":ignored,"omitted":omitted,"unavailable":unavailable,
            "note":"Locations are parsed hints. Snippets describe the current files. Check the original log before editing."}),
        )
    }
}
