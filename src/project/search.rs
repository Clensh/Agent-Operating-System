mod candidates;
use super::{
    Index, context,
    scan::{Source, Target},
};
use anyhow::{Result, ensure};
use candidates::matching_lines;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub scanned: usize,
    pub skipped: usize,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    pub elapsed_ms: f64,
}

impl<T> Hits<T> {
    pub(super) fn empty() -> Self {
        Self {
            results: vec![],
            file_hashes: BTreeMap::new(),
            source_sha256: None,
            scanned: 0,
            skipped: 0,
            truncated: false,
            next: None,
            elapsed_ms: 0.,
        }
    }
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

/// Bytes with the high bit set stop an ASCII scan for Unicode handling.
pub(super) fn ascii_word(byte: u8) -> bool {
    const WORD: [bool; 256] = {
        let mut table = [false; 256];
        let mut i = 0;
        while i < 256 {
            let b = i as u8;
            table[i] = b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$');
            i += 1;
        }
        table
    };
    WORD[byte as usize]
}

pub(super) fn word(c: char) -> bool {
    if c.is_ascii() {
        ascii_word(c as u8)
    } else {
        c.is_alphanumeric()
    }
}

pub(crate) struct LineQuery<'a> {
    pub kind: Search,
    pub text: &'a str,
    pub cursor: Option<&'a str>,
    pub limit: usize,
}

impl LineQuery<'_> {
    pub(super) fn target(&self) -> Result<Target<'_>> {
        validate(self.text)?;
        ensure!(
            self.kind != Search::Identifier || self.text.chars().all(word),
            "expected an identifier"
        );
        let method = match self.kind {
            Search::Literal => "Literal",
            Search::Identifier => "Identifier",
            Search::Declaration => "Declaration",
        };
        Ok(Target {
            method,
            query: self.text.into(),
            cursor: self.cursor,
        })
    }

    pub(super) fn collect<R: From<Line>>(
        &self,
        needle: &Finder,
        source: &Source<'_>,
        skip: usize,
        page: &mut Hits<R>,
    ) -> Option<usize> {
        let mut recorded = false;
        let whole = self.kind == Search::Identifier;
        for (n, line, position) in matching_lines(source.body, needle, skip, whole) {
            if self.kind == Search::Declaration && !context::declaration(line, self.text) {
                continue;
            }
            if page.results.len() >= self.limit.clamp(1, 80) {
                return Some(n);
            }
            if !recorded {
                page.file_hashes.insert(source.path.into(), source.hash());
                recorded = true;
            }
            let from = line.floor_char_boundary(position.saturating_sub(100));
            page.results.push(
                Line {
                    path: source.path.into(),
                    line: n + 1,
                    text: line[from..].chars().take(300).collect(),
                }
                .into(),
            );
        }
        None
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
        let query = LineQuery {
            kind,
            text: q,
            cursor,
            limit,
        };
        let target = query.target()?;
        let needle = Finder::new(q.as_bytes());
        self.scan_one(directory, target, |source, skip, page| {
            query.collect(&needle, source, skip, page)
        })
    }
}
