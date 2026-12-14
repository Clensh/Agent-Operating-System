//! Find exact copies after trimming the two ends of each line. Keep interior
//! whitespace, literals, comments and identifiers. Never rewrite a match.
use super::{Index, files, scan::Target};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Deserialize)]
pub(crate) struct Selection {
    path: String,
    start: usize,
    end: usize,
    directory: Option<String>,
    cursor: Option<String>,
    expected_sha256: Option<String>,
}

impl Index {
    pub(crate) fn duplicates(&self, selection: Selection, limit: usize) -> Result<Value> {
        let Selection {
            path,
            start,
            end,
            directory,
            cursor,
            expected_sha256,
        } = selection;
        ensure!(
            start > 0 && end > start && end <= 1_000_000 && end - start < 32,
            "select 2–32 complete lines"
        );
        let (body, hash) = self.verified_text(&path, expected_sha256.as_deref())?;
        let length = end - start + 1;
        let lines: Vec<_> = body
            .lines()
            .skip(start - 1)
            .take(length)
            .map(str::trim)
            .collect();
        ensure!(lines.len() == length, "selection extends past the file");
        let bytes: usize = lines.iter().map(|line| line.len()).sum();
        ensure!(
            (16..=16384).contains(&bytes),
            "select 16 bytes to 16 KiB of text"
        );
        let anchor = lines
            .iter()
            .max_by_key(|s| s.len())
            .expect("validated selection");
        let prefilter = memchr::memmem::Finder::new(anchor.as_bytes());
        let query = format!("{path}\0{hash}\0{start}\0{end}");
        let mut pages = self.scan(
            directory.as_deref().unwrap_or("."),
            &[Target {
                method: "copies",
                query: &query,
                cursor: cursor.as_deref(),
            }],
            |_, source, skip, page| {
                prefilter.find(source.body.as_bytes())?;
                let mut window = VecDeque::with_capacity(length);
                for (i, line) in source.body.lines().enumerate().skip(skip) {
                    if window.len() == length {
                        window.pop_front();
                    }
                    window.push_back(line.trim());
                    if window.len() < length || !window.iter().eq(&lines) {
                        continue;
                    }
                    let first = i + 2 - length;
                    if source.path == path && first == start {
                        continue;
                    }
                    if page.results.len() >= limit {
                        return Some(first - 1);
                    }
                    page.file_hashes
                        .entry(source.path.into())
                        .or_insert_with(|| source.hash());
                    page.results
                        .push(json!({"path":source.path,"start":first,"end":i+1}));
                }
                None
            },
        )?;
        ensure!(
            files::read_text(&self.root, &path)? == body,
            "selection changed during search"
        );
        let mut result = serde_json::to_value(pages.pop().expect("single query"))?;
        result["source_sha256"] = json!(hash);
        Ok(result)
    }
}
