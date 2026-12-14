//! Bounded traversal for text and symbol queries. All readers apply the
//! same path policy, byte limit, timing budget and continuation validation.
use super::{Hits, Index, files};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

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

impl Index {
    /// Each visitor returns the first unreported line, or None to advance.
    /// The buffer is reused within a request. No source bytes survive it.
    pub(super) fn scan<T>(
        &self,
        directory: &str,
        cursor: Option<&str>,
        method: &str,
        query: &str,
        mut visit: impl FnMut(&str, &str, usize, &mut Vec<T>) -> Option<usize>,
    ) -> Result<Hits<T>> {
        let start = Instant::now();
        let (prefix, paths) = self.subtree(directory)?;
        // The signature covers all sorted names, preserving case. Computing
        // it only when a cursor is needed avoids hashing an entire small scan.
        let key = std::cell::LazyCell::new(|| {
            format!("{}\0{method}\0{prefix}\0{query}", self.signature())
        });
        let begin = Position::parse(cursor, paths.len())?;
        let mut buf = Vec::new();
        let mut results = vec![];
        let (mut bytes, mut skipped, mut scanned) = (0, 0, 0);
        let mut next = None;
        for (file, path) in paths.iter().enumerate().skip(begin.file) {
            if scanned > 0
                && (bytes >= 24 * 1024 * 1024 || start.elapsed() > Duration::from_millis(350))
            {
                next = Some(Position { file, line: 0 }.token(&key, path, ""));
                break;
            }
            scanned += 1;
            let body = files::read_into(&self.root, path, &mut buf)
                .and_then(|()| Ok(std::str::from_utf8(&buf)?));
            bytes += buf.len();
            let skip = if file == begin.file {
                if let Some(token) = cursor {
                    ensure!(
                        (begin.line == 0 || body.is_ok())
                            && begin.token(&key, path, body.as_ref().copied().unwrap_or_default())
                                == token,
                        "stale or mismatched cursor, start over"
                    );
                }
                begin.line
            } else {
                0
            };
            let Ok(body) = body else {
                skipped += 1;
                continue;
            };
            if let Some(line) = visit(path, body, skip, &mut results) {
                next = Some(Position { file, line }.token(&key, path, body));
                break;
            }
        }

        Ok(Hits {
            results,
            file_hashes: Default::default(),
            scanned,
            skipped,
            truncated: next.is_some(),
            next,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.,
        })
    }
}
