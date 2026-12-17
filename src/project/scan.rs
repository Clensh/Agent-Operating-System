//! Bounded traversal for text and symbol queries. All readers apply the
//! same path policy, byte limit, timing budget and continuation validation.
mod batch;
mod reader;
use super::{Hits, Index, files};
use anyhow::{Context, Result, ensure};
pub(crate) use batch::Query;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    cell::OnceCell,
    time::{Duration, Instant},
};

/// A continuation is a position, not a file capability. Always look up the
/// path in the current scoped inventory. Bind it to the request and also to
/// the file bytes when resuming mid-file, so shifted lines cannot be skipped.
struct Position {
    file: usize,
    line: usize,
}
impl Position {
    fn parse(token: Option<&str>, count: usize) -> Result<Self> {
        let Some(token) = token else {
            return Ok(Self { file: 0, line: 0 });
        };
        let mut fields = token.split(':');
        let file = fields.next().context("missing file offset")?.parse()?;
        let line = fields.next().context("missing line offset")?.parse()?;
        ensure!(
            file < count && line <= files::MAX_FILE_BYTES,
            "invalid or stale cursor"
        );
        Ok(Self { file, line })
    }

    fn token(&self, query: &str, path: &str, text: &str) -> String {
        let position = format!("{}:{}", self.file, self.line);
        let mut sha = Sha256::new();
        sha.update(format!("{query}\0{path}\0{position}\0"));
        if self.line > 0 {
            sha.update(text);
        }
        format!("{position}:{:x}", sha.finalize())
    }
}

pub(super) struct Target<'a> {
    pub method: &'static str,
    pub query: Cow<'a, str>,
    pub cursor: Option<&'a str>,
}

pub(super) struct Source<'a> {
    pub path: &'a str,
    pub body: &'a str,
    digest: OnceCell<String>,
}

impl Source<'_> {
    pub fn hash(&self) -> String {
        self.digest.get_or_init(|| files::digest(self.body)).clone()
    }
}

impl Index {
    /// Each visitor gets its own continuation and result limit. Compatible
    /// queries share one open, UTF-8 check and optional digest per source file.
    fn scan<T>(
        &self,
        directory: &str,
        targets: &[Target<'_>],
        mut visit: impl FnMut(usize, &Source<'_>, usize, &mut Hits<T>) -> Option<usize>,
    ) -> Result<Vec<Result<Hits<T>>>> {
        let start = Instant::now();
        let (prefix, paths) = self.subtree(directory)?;
        let mut active = Vec::with_capacity(targets.len());
        let mut pages: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let position = Position::parse(target.cursor, paths.len())?;
                active.push((i, position));
                Ok(Hits::empty())
            })
            .collect();
        let Some((_, start_at)) = active.first() else {
            return Ok(pages);
        };
        let first = start_at.file;
        ensure!(
            active.iter().all(|(_, p)| p.file == first),
            "incompatible cursors"
        );
        let token = |i: usize, p: &Position, path: &str, body: &str| {
            let t = &targets[i];
            let key = format!("{}\0{}\0{prefix}\0{}", self.signature(), t.method, t.query);
            p.token(&key, path, body)
        };
        let mut bytes = 0;
        reader::walk(&self.root, &paths[first..], |offset, body, size| {
            let file = first + offset;
            let path = paths[file].as_str();
            bytes += size;
            let source = body.map(|body| Source {
                path,
                body,
                digest: OnceCell::new(),
            });
            // A cursor is bound to one query. Drop invalid and
            // finished requests from subsequent files without redoing work.
            active.retain(|&(i, ref position)| {
                let mut skip = 0;
                if offset == 0
                    && let Some(cursor) = targets[i].cursor
                {
                    skip = position.line;
                    if (skip > 0 && body.is_none())
                        || token(i, position, path, body.unwrap_or_default()) != cursor
                    {
                        pages[i] = Err(anyhow::anyhow!("stale or mismatched cursor, start over"));
                        return false;
                    }
                }
                let page = pages[i].as_mut().expect("active query");
                page.scanned += 1;
                let Some(source) = &source else {
                    page.skipped += 1;
                    return true;
                };
                if let Some(line) = visit(i, source, skip, page) {
                    page.next = Some(token(i, &Position { file, line }, path, source.body));
                    page.truncated = true;
                    return false;
                }
                true
            });
            if active.is_empty() {
                return Ok(false);
            }
            if (bytes >= 24 * 1024 * 1024 || start.elapsed() > Duration::from_millis(350))
                && let Some(path) = paths.get(file + 1)
            {
                let position = Position {
                    file: file + 1,
                    line: 0,
                };
                for &(i, _) in &active {
                    let page = pages[i].as_mut().expect("active query");
                    page.truncated = true;
                    page.next = Some(token(i, &position, path, ""));
                }
                return Ok(false);
            }
            Ok(true)
        })?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        for page in pages.iter_mut().flatten() {
            page.elapsed_ms = elapsed;
        }
        Ok(pages)
    }

    pub(super) fn scan_one<T>(
        &self,
        directory: &str,
        target: Target<'_>,
        mut visit: impl FnMut(&Source<'_>, usize, &mut Hits<T>) -> Option<usize>,
    ) -> Result<Hits<T>> {
        self.scan(directory, &[target], |_, source, skip, page| {
            visit(source, skip, page)
        })?
        .pop()
        .expect("single query")
    }
}
