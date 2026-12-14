use super::{Index, context};
use anyhow::{Result, ensure};
use memchr::memmem::Finder;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Debug)]
pub struct Line {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Serialize, Debug)]
pub struct Hits<T> {
    pub results: Vec<T>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub file_hashes: BTreeMap<String, String>,
    pub scanned: usize,
    pub skipped: usize,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    pub elapsed_ms: f64,
}

pub fn validate(q: &str) -> Result<()> {
    ensure!(
        !q.trim().is_empty() && q.len() <= 200 && !q.chars().any(char::is_control),
        "use a single query of 1–200 bytes"
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Search {
    Literal,
    Declaration,
    Identifier,
}

pub(super) fn word(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}

impl Search {
    fn locate(self, q: &str, finder: &Finder, line: &str) -> Option<usize> {
        let mut positions = finder.find_iter(line.as_bytes());
        match self {
            Self::Literal => positions.next(),
            Self::Declaration => positions.next().filter(|_| context::declaration(line, q)),
            Self::Identifier => positions
                .find(|&i| !line[..i].ends_with(word) && !line[i + q.len()..].starts_with(word)),
        }
    }
}

impl Index {
    pub fn find(&self, q: &str, limit: usize) -> Result<Hits<String>> {
        self.names().search(&self.paths, q, limit)
    }

    pub fn grep(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.search(Search::Literal, q, ".", None, limit)
    }

    pub fn symbols(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.search(Search::Declaration, q, ".", None, limit)
    }

    pub fn search(
        &self,
        kind: Search,
        q: &str,
        directory: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Hits<Line>> {
        validate(q)?;
        ensure!(
            kind != Search::Identifier || q.chars().all(word),
            "expected an identifier"
        );
        let needle = Finder::new(q.as_bytes());
        let mut hashes = BTreeMap::new();
        let mut page = self.scan(
            directory,
            cursor,
            &format!("{kind:?}"),
            q,
            |path, body, skip, results| {
                needle.find(body.as_bytes())?;
                let mut recorded = false;
                for (n, line) in body.lines().enumerate().skip(skip) {
                    if let Some(position) = kind.locate(q, &needle, line) {
                        if results.len() >= limit.clamp(1, 80) {
                            return Some(n);
                        }
                        if !recorded {
                            hashes.insert(path.to_owned(), super::files::digest(body));
                            recorded = true;
                        }
                        let from = line.floor_char_boundary(position.saturating_sub(100));
                        let text = line[from..].chars().take(300).collect();
                        results.push(Line {
                            path: path.into(),
                            line: n + 1,
                            text,
                        });
                    }
                }
                None
            },
        )?;
        page.file_hashes = hashes;
        Ok(page)
    }
}
