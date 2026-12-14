use super::{Index, context, files};
use anyhow::{Context, Result, ensure};
use memchr::memmem::Finder;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

#[derive(Serialize, Debug)]
pub struct Line {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Serialize, Debug)]
pub struct Hits<T> {
    pub results: Vec<T>,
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

fn word(c: char) -> bool {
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
    pub fn find(&self, q: &str, limit: usize) -> Result<Hits<String>> {
        self.names.search(&self.paths, q, limit)
    }

    pub fn grep(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.search(Search::Literal, q, ".", None, limit)
    }

    pub fn symbols(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.search(Search::Declaration, q, ".", None, limit)
    }

    /// Keep scans interruptible at file boundaries. Always visit at least one
    /// file, even on a busy machine, so following next makes forward progress.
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
        let start = Instant::now();
        let (prefix, paths) = self.subtree(directory)?;
        let key = format!("{kind:?}\0{prefix}\0{q}");
        let begin = Position::parse(cursor, paths.len())?;
        let needle = Finder::new(q.as_bytes());
        let mut results = vec![];
        let (mut bytes, mut skipped, mut scanned) = (0, 0, 0);
        let mut next = None;
        'paths: for (file, path) in paths.iter().enumerate().skip(begin.file) {
            if scanned > 0
                && (bytes >= 24 * 1024 * 1024 || start.elapsed() > Duration::from_millis(350))
            {
                next = Some(Position { file, line: 0 }.token(&key, path, ""));
                break;
            }
            scanned += 1;
            let body = files::read_text(&self.root, path);
            let skip = if file == begin.file {
                if let Some(token) = cursor {
                    ensure!(
                        (begin.line == 0 || body.is_ok())
                            && begin.token(&key, path, body.as_deref().unwrap_or_default())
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
            bytes += body.len();
            if needle.find(body.as_bytes()).is_none() {
                continue;
            }
            for (n, line) in body.lines().enumerate().skip(skip) {
                if let Some(position) = kind.locate(q, &needle, line) {
                    if results.len() >= limit.clamp(1, 80) {
                        next = Some(Position { file, line: n }.token(&key, path, &body));
                        break 'paths;
                    }
                    let from = line.floor_char_boundary(position.saturating_sub(100));
                    let text = line[from..].chars().take(300).collect();
                    results.push(Line {
                        path: path.clone(),
                        line: n + 1,
                        text,
                    });
                }
            }
        }
        Ok(Hits {
            results,
            scanned,
            skipped,
            truncated: next.is_some(),
            next,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.,
        })
    }
}
