use super::{Index, files};
use anyhow::{Result, ensure};
use serde::Serialize;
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
    pub elapsed_ms: f64,
}

pub fn validate(q: &str) -> Result<()> {
    ensure!(
        !q.trim().is_empty() && q.len() <= 200 && !q.chars().any(char::is_control),
        "use a single query of 1–200 bytes"
    );
    Ok(())
}
impl Index {
    pub fn find(&self, q: &str, limit: usize) -> Result<Hits<String>> {
        self.names.search(&self.paths, q, limit)
    }

    /// Literal, case-sensitive search. Each reader has an explicit work budget,
    /// even when the repository contains generated assets or pathological lines.
    pub fn grep(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.match_lines(q, limit, |_| true)
    }

    pub fn symbols(&self, q: &str, limit: usize) -> Result<Hits<Line>> {
        self.match_lines(q, limit, |line| super::context::declaration(line, q))
    }

    fn match_lines(
        &self,
        q: &str,
        limit: usize,
        accept: impl Fn(&str) -> bool,
    ) -> Result<Hits<Line>> {
        validate(q)?;
        let start = Instant::now();
        let needle = memchr::memmem::Finder::new(q.as_bytes());
        let mut results = vec![];
        let (mut bytes, mut skipped, mut scanned) = (0, 0, 0);
        let mut truncated = false;
        'paths: for path in &self.paths {
            if bytes >= 24 * 1024 * 1024 || start.elapsed() > Duration::from_millis(350) {
                truncated = true;
                break;
            }
            scanned += 1;
            let Ok(body) = files::read_text(&self.root, path) else {
                skipped += 1;
                continue;
            };
            bytes += body.len();
            if needle.find(body.as_bytes()).is_none() {
                continue;
            }
            for (n, line) in body.lines().enumerate() {
                if let Some(position) = needle.find(line.as_bytes())
                    && accept(line)
                {
                    if results.len() >= limit.clamp(1, 80) {
                        truncated = true;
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
            truncated,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.,
        })
    }
}
