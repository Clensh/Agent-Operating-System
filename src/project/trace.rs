//! Locate several identifiers in one pass. Return line numbers and a digest,
//! so callers can fetch only the excerpts they need and detect later edits.
mod matching;
use super::{Hits, Index, context, search};
use anyhow::{Result, ensure};
use matching::{Tokens, matching_spans};
use memchr::memmem::Finder;
use serde::Serialize;
use std::collections::BTreeMap;

const SAMPLES: usize = 8;
pub const MAX_SYMBOLS: usize = 12;
pub const MAX_FILES: usize = 24;

#[derive(Default, Debug, Serialize)]
pub struct Locations {
    pub matching_lines: usize,
    pub lines: Vec<usize>,
    pub declarations: Vec<usize>,
}

impl Locations {
    fn record(&mut self, line: usize, declaration: bool) {
        self.matching_lines += 1;
        if self.lines.len() < SAMPLES {
            self.lines.push(line);
        }
        if declaration && self.declarations.len() < SAMPLES {
            self.declarations.push(line);
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Trace {
    pub path: String,
    pub sha256: String,
    pub test_candidate: bool,
    pub symbols: BTreeMap<String, Locations>,
}

pub(super) struct Pattern<'a> {
    tokens: Tokens<'a>,
    names: &'a [&'a str],
    needles: Vec<Finder<'a>>,
    limit: usize,
}
impl<'a> Pattern<'a> {
    pub fn new(names: &'a [&'a str], limit: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_SYMBOLS).contains(&names.len()),
            "expected 1–12 symbols"
        );
        let mut needles = Vec::with_capacity(names.len());
        for (i, &name) in names.iter().enumerate() {
            search::validate(name)?;
            ensure!(name.chars().all(search::word), "expected an identifier");
            ensure!(!names[..i].contains(&name), "duplicate symbol");
            needles.push(Finder::new(name.as_bytes()));
        }
        let tokens = Tokens::new(names);

        Ok(Self {
            names,
            tokens,
            needles,
            limit: limit.clamp(1, MAX_FILES),
        })
    }

    pub fn target(&self, cursor: Option<&'a str>) -> super::scan::Target<'a> {
        super::scan::Target {
            cursor,
            method: "trace",
            query: self.names.join("\0").into(),
        }
    }

    pub fn collect<R: From<Trace>>(
        &self,
        source: &super::scan::Source<'_>,
        page: &mut Hits<R>,
    ) -> Option<usize> {
        let names = self.names;
        let (path, body, results) = (source.path, source.body, &mut page.results);
        // One pending span is enough to rule out absent files before
        // allocating the per-symbol lists.
        let mut spans = matching_spans(body, &self.needles).peekable();
        spans.peek()?;
        let mut locations: Vec<_> = names.iter().map(|_| Locations::default()).collect();
        for (first, span) in spans {
            for (n, line) in span.lines().enumerate() {
                let mut bits = self.tokens.line_mask(line);
                if bits == 0 {
                    continue;
                }
                let declaration = context::declaration_name(line);
                // One bit per requested name, even if it occurs repeatedly.
                while bits != 0 {
                    let i = bits.trailing_zeros() as usize;
                    locations[i].record(first + n + 1, declaration == Some(names[i]));
                    bits &= bits - 1;
                }
            }
        }
        if locations.iter().all(|l| l.matching_lines == 0) {
            return None;
        }
        if results.len() >= self.limit {
            return Some(0);
        }
        let symbols = names
            .iter()
            .zip(locations)
            .filter(|(_, l)| l.matching_lines > 0)
            .map(|(&name, l)| (name.to_owned(), l))
            .collect();
        results.push(
            Trace {
                path: path.into(),
                sha256: source.hash(),
                test_candidate: context::test_path(path),
                symbols,
            }
            .into(),
        );
        None
    }
}
impl Index {
    pub fn trace(
        &self,
        names: &[&str],
        directory: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Hits<Trace>> {
        let pattern = Pattern::new(names, limit)?;
        self.scan_one(directory, pattern.target(cursor), |source, _, page| {
            pattern.collect(source, page)
        })
    }
}
