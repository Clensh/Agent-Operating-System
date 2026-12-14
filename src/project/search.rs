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
    fn target(&self) -> Result<Target<'_>> {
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
            query: self.text,
            cursor: self.cursor,
        })
    }

    fn collect(
        &self,
        needle: &Finder,
        source: &Source<'_>,
        skip: usize,
        page: &mut Hits<Line>,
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
            page.results.push(Line {
                path: source.path.into(),
                line: n + 1,
                text: line[from..].chars().take(300).collect(),
            });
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
        self.search_group(
            directory,
            &[LineQuery {
                kind,
                text: q,
                cursor,
                limit,
            }],
        )
        .map(|mut pages| pages.pop().expect("single query"))
    }

    pub(crate) fn search_group(
        &self,
        directory: &str,
        queries: &[LineQuery<'_>],
    ) -> Result<Vec<Hits<Line>>> {
        let targets = queries
            .iter()
            .map(LineQuery::target)
            .collect::<Result<Vec<_>>>()?;
        let needles: Vec<_> = queries
            .iter()
            .map(|q| Finder::new(q.text.as_bytes()))
            .collect();
        self.scan(directory, &targets, |i, source, skip, page| {
            queries[i].collect(&needles[i], source, skip, page)
        })
    }
}
