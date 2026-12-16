//! Advisory file counters for live steps and interrupted commands.
//! A test can print arbitrary text. Only the complete reporter summary
//! and exit status can decide success or supply the reported pass count.
use super::{decimal, vitest};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

const LINE_LIMIT: usize = 1024;
const BUDGET: usize = crate::command::OBSERVED_PREFIX;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::run::ci) struct Counts {
    files: u32,
    listed: u64,
    failed_files: u32,
    failed_tests: u64,
    skipped: u64,
    todo: u64,
    file_ms: u64,
    longest_ms: u32,
    limited: bool,
}

impl Counts {
    pub(in crate::run::ci) fn detail(&self) -> String {
        let plural = |n: u64| if n == 1 { "" } else { "s" };
        let mut s = format!(
            "partial · {} file report{} · {} test{} listed",
            self.files,
            plural(self.files.into()),
            self.listed,
            plural(self.listed)
        );
        if self.failed_files > 0 {
            let _ = write!(
                s,
                " · {} failed file{} · {} failed test{}",
                self.failed_files,
                plural(self.failed_files.into()),
                self.failed_tests,
                plural(self.failed_tests)
            );
        }
        if self.limited {
            s.push_str(" · output limit");
        }
        s
    }
}

struct Row {
    error: bool,
    total: u32,
    failed: u32,
    skipped: u32,
    todo: u32,
    ms: u32,
}

fn parse(line: &[u8]) -> Option<Row> {
    let line = std::str::from_utf8(line).ok()?;
    let text = vitest::plain(line.strip_suffix('\r').unwrap_or(line))?;
    let (mark, label) = text.strip_prefix(' ')?.split_once(' ')?;
    let error = match mark {
        "❯" | "×" => true,
        "✓" | "↓" => false,
        _ => return None,
    };
    let (path, summary) = label.rsplit_once(" (")?;
    if path.trim().is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let (stats, duration) = summary.split_once(')')?;
    let ms = if duration.is_empty() {
        0
    } else {
        decimal(duration.strip_prefix(' ')?.strip_suffix("ms")?)?
    };
    let mut fields = stats.split(" | ");
    let (n, tests) = fields.next()?.split_once(' ')?;
    if !matches!(tests, "test" | "tests") {
        return None;
    }
    let total = decimal(n)?;
    let mut row = Row {
        error,
        total,
        failed: 0,
        skipped: 0,
        todo: 0,
        ms,
    };
    let mut left = total;
    for field in fields {
        let (num, kind) = field.split_once(' ')?;
        let value = decimal(num).filter(|n| *n > 0)?;
        let target = match kind {
            "failed" if error => &mut row.failed,
            "skipped" => &mut row.skipped,
            "todo" => &mut row.todo,
            _ => return None,
        };
        if *target != 0 {
            return None;
        }
        left = left.checked_sub(value)?;
        *target = value;
    }
    Some(row)
}

#[derive(Default)]
pub(in crate::run::ci) struct Observed {
    seen: usize,
    line: Vec<u8>,
    oversized: bool,
    total: Counts,
}

impl Observed {
    pub(in crate::run::ci) fn counts(&self) -> Option<Counts> {
        (self.total.files > 0).then_some(self.total)
    }

    /// The pipeline may trim the interior of a bulk stream beyond this
    /// prefix. Never combine fragments across a possible gap.
    pub(in crate::run::ci) fn feed(&mut self, data: &[u8]) -> Option<Counts> {
        let before = self.total;
        let keep = data.len().min(BUDGET - self.seen);
        self.seen += keep;
        self.total.limited |= keep < data.len();
        let mut data = &data[..keep];
        while !data.is_empty() {
            let full = memchr::memchr(b'\n', data);
            let body = &data[..full.unwrap_or(data.len())];
            self.oversized |= self.line.len() + body.len() > LINE_LIMIT;
            if self.oversized {
                self.total.limited = true;
            } else if full.is_some() && self.line.is_empty() {
                record(&mut self.total, body);
            } else {
                self.line.extend_from_slice(body);
                if full.is_some() {
                    record(&mut self.total, &self.line);
                }
            }
            if full.is_some() {
                self.line.clear();
                self.oversized = false;
                data = &data[body.len() + 1..];
            } else {
                break;
            }
        }
        if self.total == before {
            None
        } else {
            self.counts()
        }
    }
}

fn record(t: &mut Counts, line: &[u8]) {
    // Fast reject the usual nested test descriptions and application logs.
    if !matches!(line, [b' ', b'\x1b' | 0x80.., ..] | [b'\x1b', ..]) {
        return;
    }
    if let Some(row) = parse(line) {
        t.files += 1;
        t.listed += u64::from(row.total);
        t.failed_files += u32::from(row.error);
        t.failed_tests += u64::from(row.failed);
        t.skipped += u64::from(row.skipped);
        t.todo += u64::from(row.todo);
        t.file_ms += u64::from(row.ms);
        t.longest_ms = t.longest_ms.max(row.ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_through_any_split_in_a_multibyte_marker_or_colour_sequence() {
        let row=" \x1b[32m✓\x1b[39m \x1b[46m browser \x1b[49m ok.test.ts \x1b[2m(4 tests | 1 skipped | 1 todo)\x1b[22m 3ms\x1b[0m\r\n".as_bytes();
        for pos in 0..=row.len() {
            let mut observed = Observed::default();
            observed.feed(&row[..pos]);
            observed.feed(&row[pos..]);
            let n = observed.counts().unwrap();
            assert_eq!(
                (n.files, n.listed, n.skipped, n.todo, n.longest_ms),
                (1, 4, 1, 1, 3)
            );
        }
    }

    #[test]
    fn discard_an_entire_long_line_and_invalid_or_nested_records() {
        let mut log = Observed::default();
        for line in [
            "   ✓ nested (9 tests) 7ms\n",
            " ✓ x (2 tests | 1 failed) 3ms\n",
            " ❯ x (9 tests | 8 skipped | 3 todo) 1ms\n",
            " ❯ x (4 tests | 2 failed | 1 failed)\n",
            " ✓ x (4294967296 tests) 2ms\n",
            " ✓ x (1 test) 1ms extra\n",
            " ✓ a\x1b[2Jb (2 tests) 3ms\n",
        ] {
            assert!(log.feed(line.as_bytes()).is_none());
        }
        log.feed(&[b'x'; LINE_LIMIT + 1]);
        assert!(log.feed(" ✓ x (1 test) 1ms\n".as_bytes()).is_none());
        let totals = log
            .feed(" ↓ todo.test.ts (1 test | 1 todo)\n ❯ x (7 tests)".as_bytes())
            .unwrap();
        assert_eq!(
            (totals.files, totals.listed, totals.todo, totals.limited),
            (1, 1, 1, true)
        );
        assert_eq!(log.feed(b"\n").unwrap().failed_files, 1);
    }
}
