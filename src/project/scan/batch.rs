//! Build matchers once per request. A batch walks the directory once and
//! serializes the same rows as the corresponding standalone methods.
use super::{Index, Target};
use crate::project::{Hits, Line, LineQuery, Trace, duplicates, trace};
use anyhow::Result;
use memchr::memmem::Finder;
use serde::Serialize;

pub(crate) enum Query<'a> {
    Lines(LineQuery<'a>),
    Copies(duplicates::Selection<'a>, usize),
    Symbols {
        names: Vec<&'a str>,
        cursor: Option<&'a str>,
        limit: usize,
    },
}

impl<'a> Query<'a> {
    pub fn first(&self) -> &'a str {
        let cursor = match self {
            Self::Lines(query) => query.cursor,
            Self::Copies(q, _) => q.cursor,
            Self::Symbols { cursor, .. } => *cursor,
        };
        cursor
            .and_then(|s| s.split_once(':'))
            .map_or("0", |(n, _)| n)
    }

    fn prepare(&self, index: &Index) -> Result<(Target<'_>, Matcher<'_>)> {
        match self {
            Self::Copies(selection, limit) => {
                let (target, pattern) = duplicates::Pattern::new(index, *selection, *limit)?;
                Ok((target, Matcher::Copies(pattern)))
            }
            Self::Lines(q) => Ok((q.target()?, Matcher::Line(q, Finder::new(q.text)))),
            Self::Symbols {
                names,
                cursor,
                limit,
            } => {
                let pattern = trace::Pattern::new(names, *limit)?;
                Ok((pattern.target(*cursor), Matcher::Trace(Box::new(pattern))))
            }
        }
    }
}

enum Matcher<'a> {
    Line(&'a LineQuery<'a>, Finder<'a>),
    Trace(Box<trace::Pattern<'a>>),
    Copies(duplicates::Pattern<'a>),
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Row {
    Line(Line),
    Trace(Trace),
    Copy(duplicates::Block),
}
impl From<Line> for Row {
    fn from(line: Line) -> Self {
        Self::Line(line)
    }
}
impl From<Trace> for Row {
    fn from(trace: Trace) -> Self {
        Self::Trace(trace)
    }
}

impl From<duplicates::Block> for Row {
    fn from(block: duplicates::Block) -> Self {
        Self::Copy(block)
    }
}

impl Index {
    pub(crate) fn search_group(
        &self,
        directory: &str,
        queries: &[Query<'_>],
    ) -> Result<Vec<Result<Hits<Row>>>> {
        // Compile all valid searches. A malformed symbol or changed selection
        // must not force its neighbors to read every file a second time.
        let mut errors = Vec::new();
        let mut targets = Vec::with_capacity(queries.len());
        let mut matchers = Vec::with_capacity(queries.len());
        for (i, query) in queries.iter().enumerate() {
            match query.prepare(self) {
                Ok((target, matcher)) => {
                    targets.push(target);
                    matchers.push(matcher);
                }
                Err(e) => errors.push((i, e)),
            }
        }
        let mut pages = self.scan(
            directory,
            &targets,
            |i, source, skip, page| match &matchers[i] {
                Matcher::Line(query, needle) => query.collect(needle, source, skip, page),
                Matcher::Trace(pattern) => pattern.collect(source, page),
                Matcher::Copies(pattern) => pattern.collect(source, skip, page),
            },
        )?;
        for (matcher, result) in matchers.into_iter().zip(&mut pages) {
            if let Matcher::Copies(pattern) = matcher
                && let Ok(page) = result
                && let Err(error) = pattern.finish(self, page)
            {
                *result = Err(error);
            }
        }
        for (i, error) in errors {
            pages.insert(i, Err(error));
        }
        Ok(pages)
    }
}
