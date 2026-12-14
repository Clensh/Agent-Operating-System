//! Locate several identifiers in one pass. Return line numbers and a digest,
//! so callers can fetch only the excerpts they need and detect later edits.
use super::{Hits, Index, context, search};
use anyhow::{Result, ensure};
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
    #[serde(skip)]
    last: usize,
}

impl Locations {
    fn record(&mut self, line: usize, declaration: bool) {
        if line == self.last {
            return;
        }
        self.last = line;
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

impl Index {
    pub fn trace(
        &self,
        names: &[&str],
        directory: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Hits<Trace>> {
        ensure!(
            (1..=MAX_SYMBOLS).contains(&names.len()),
            "expected 1–12 symbols"
        );
        let mut needles = Vec::with_capacity(names.len());
        let mut wanted = BTreeMap::new();
        for (i, &name) in names.iter().enumerate() {
            search::validate(name)?;
            ensure!(name.chars().all(search::word), "expected an identifier");
            ensure!(wanted.insert(name, i).is_none(), "duplicate symbol");
            needles.push(Finder::new(name.as_bytes()));
        }
        self.scan(
            directory,
            &[super::scan::Target {
                cursor,
                method: "trace",
                query: &names.join("\0"),
            }],
            |_, source, _, page| {
                let (path, body, results) = (source.path, source.body, &mut page.results);
                // Most files contain none of these identifiers. Avoid splitting
                // them into tokens or allocating a result for each name.
                if !needles.iter().any(|q| q.find(body.as_bytes()).is_some()) {
                    return None;
                }
                let mut locations: Vec<_> = names.iter().map(|_| Locations::default()).collect();
                for (n, line) in body.lines().enumerate() {
                    let mut declaration = None;
                    for token in line.split(|c| !search::word(c)).filter(|t| !t.is_empty()) {
                        if let Some(&i) = wanted.get(token) {
                            let found =
                                declaration.get_or_insert_with(|| context::declaration_name(line));
                            locations[i].record(n + 1, *found == Some(token));
                        }
                    }
                }
                if locations.iter().all(|l| l.matching_lines == 0) {
                    return None;
                }
                if results.len() >= limit.clamp(1, MAX_FILES) {
                    return Some(0);
                }
                let symbols = names
                    .iter()
                    .zip(locations)
                    .filter(|(_, l)| l.matching_lines > 0)
                    .map(|(&name, l)| (name.to_owned(), l))
                    .collect();
                results.push(Trace {
                    path: path.into(),
                    sha256: source.hash(),
                    test_candidate: context::test_path(path),
                    symbols,
                });
                None
            },
        )
        .map(|mut pages| pages.pop().expect("single query"))
    }
}
