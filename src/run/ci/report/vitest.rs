//! Vitest's default terminal reporter. Read only the bounded tail, never
//! search for pass text in console output printed by individual tests.
use super::decimal;
use std::borrow::Cow;

pub(super) fn plain(line: &str) -> Option<Cow<'_, str>> {
    // Limit decoding to color and style sequences. Reject cursor motion.
    let Some((head, styled)) = line.split_once('\x1b') else {
        return Some(Cow::Borrowed(line));
    };
    let mut clean = String::with_capacity(line.len());
    clean.push_str(head);
    for part in styled.split('\x1b') {
        let (style, rest) = part.strip_prefix('[')?.split_once('m')?;
        if !style.bytes().all(|c| c.is_ascii_digit() || c == b';') {
            return None;
        }
        clean.push_str(rest);
    }
    Some(Cow::Owned(clean))
}

fn field(line: &str, label: &str) -> Option<String> {
    let clean = plain(line)?;
    Some(
        clean
            .trim()
            .strip_prefix(label)?
            .strip_prefix(' ')?
            .trim_start()
            .to_owned(),
    )
}

// Default Vitest 5 can append performance advice. Consume only whole
// diagnostic blocks, separated from the summary by a blank line.
fn advice(group: &[Cow<'_, str>]) -> bool {
    let get = |i: usize| group[i].trim();
    let title = get(group.len() - 1);
    let note = get(0);
    if title.starts_with("Isolate ") {
        return group.len() == 2
            && title.contains(" workers spawned")
            && note.contains(" faster with isolate: false");
    }
    let Some(topic) =
        note.strip_prefix("learn more: https://vitest.dev/guide/improving-performance#")
    else {
        return false;
    };
    match topic {
        "test-isolation" => {
            group.len() == 3
                && title.starts_with("Import ")
                && title.contains(" modules were evaluated ")
                && get(1).contains(" faster with isolate: false")
        }
        "test-environments" => {
            group.len() == 3
                && title.starts_with("Environment ")
                && title.contains(" was created ")
                && get(1).starts_with("create it once per worker with ")
        }
        "caching-between-reruns" => {
            (group.len() == 3 || (group.len() == 4 && get(1).starts_with("on CI this only helps ")))
                && title.starts_with("Transform ")
                && title.contains("transforming modules took ")
                && get(group.len() - 2) == "persist transforms across runs with fsModuleCache: true"
        }
        _ => false,
    }
}

fn duration<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Option<String> {
    let mut group = Vec::new();
    for line in lines {
        let line = plain(line)?;
        if line.trim().is_empty() {
            if group.is_empty() || !advice(&group) {
                return None;
            }
            group.clear();
        } else if group.is_empty()
            && let Some(s) = line.trim().strip_prefix("Duration ")
        {
            return Some(s.trim_start().to_owned());
        } else if group.len() < 4 {
            group.push(line);
        } else {
            return None;
        }
    }
    None
}

/// File-level hooks can fail independently of individual assertions.
#[derive(Default, serde::Deserialize, serde::Serialize)]
pub(in crate::run::ci) struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub expected_fail: u32,
    pub skipped: u32,
    pub todo: u32,
    pub total: u32,
}

impl Counts {
    fn parse(line: &str) -> Option<Self> {
        let (stats, total) = line.strip_suffix(')')?.rsplit_once(" (")?;
        let mut out = Self::default();
        {
            let mut allowed = [
                ("failed", &mut out.failed),
                ("passed", &mut out.passed),
                ("expected fail", &mut out.expected_fail),
                ("skipped", &mut out.skipped),
                ("todo", &mut out.todo),
            ]
            .into_iter();
            for entry in stats.split(" | ") {
                let (amount, label) = entry.split_once(' ')?;
                // Each category can appear at most once in this order.
                let (_, field) = allowed.find(|(kind, _)| *kind == label)?;
                *field = decimal(amount).filter(|n| *n > 0)?;
                out.total = out.total.checked_add(*field)?;
            }
        }
        (out.total == decimal(total)?).then_some(out)
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(in crate::run::ci) struct Breakdown {
    pub files: Counts,
    pub tests: Counts,
    #[serde(default)]
    pub errors: u32,
    #[serde(default)]
    pub type_errors: u32,
    #[serde(default)]
    pub leaks: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_percent: Option<u8>,
}

impl Breakdown {
    pub(super) fn passes(&self) -> Option<u64> {
        (self.tests.failed == 0
            && self.files.failed == 0
            && self.errors == 0
            && self.type_errors == 0
            && self.leaks == 0
            && self.files.passed > 0
            && self.tests.total >= self.files.passed
            && self.tests.passed > 0)
            .then_some(u64::from(self.tests.passed))
    }
}

// This is Vitest's own share of tracked time, not a percent of wall time.
fn test_percent(time: &str) -> Option<u8> {
    let (_, info) = time.strip_suffix(')')?.split_once(" (")?;
    let mut matched = info.split(", ").filter_map(|s| s.strip_prefix("tests "));
    let first = matched.next()?.strip_suffix('%')?.parse::<u8>().ok()?;
    (first <= 100 && matched.next().is_none()).then_some(first)
}

fn elapsed(text: &str) -> bool {
    let value = match text.split_once(" (") {
        Some((amount, other)) if other.ends_with(')') => amount,
        Some(_) => return false,
        None => text,
    };
    if let Some(ms) = value.strip_suffix("ms") {
        return decimal(ms).is_some();
    }
    super::seconds(value)
}

// Only accept these optional lines between Tests and Start at, once
// each in the reporter's order. Treat errors as failures even on exit 0.
fn problem_count(text: &str, one: &str, many: &str) -> Option<u32> {
    let (size, label) = text.split_once(' ')?;
    let n = decimal(size)?;
    (n > 0 && label == if n == 1 { one } else { many }).then_some(n)
}

pub(super) fn parse(stdout: &str) -> Option<Breakdown> {
    let mut lines = stdout.trim_end().lines().rev().peekable();
    // With both default and JSON reporters, Vitest 5 can announce the
    // output file after the terminal summary. Never open that path.
    if let Some(path) = lines.peek()?.strip_prefix("JSON report written to ") {
        if !path.starts_with('/') || !path.ends_with(".json") || path.chars().any(char::is_control)
        {
            return None;
        }
        lines.next();
        if !lines.next()?.is_empty() {
            return None;
        }
    }
    let time = duration(&mut lines)?;
    let start = field(lines.next()?, "Start at")?;
    let mut clock = start.split(':');
    for limit in [24, 60, 60] {
        let part = clock.next()?;
        if part.len() != 2 || decimal(part)? >= limit {
            return None;
        }
    }
    if clock.next().is_some() || !elapsed(&time) {
        return None;
    }
    let mut line = lines.next()?;
    let mut take = |label: &str, one, many| {
        let Some(value) = field(line, label) else {
            return Some(0);
        };
        line = lines.next()?;
        if label == "Type Errors" && value == "no errors" {
            return Some(0);
        }
        problem_count(&value, one, many)
    };
    let leaks = take("Leaks", "leak", "leaks")?;
    let errors = take("Errors", "error", "errors")?;
    let type_errors = take("Type Errors", "failed", "failed")?;
    Some(Breakdown {
        leaks,
        errors,
        type_errors,
        tests: Counts::parse(&field(line, "Tests")?)?,
        files: Counts::parse(&field(lines.next()?, "Test Files")?)?,
        test_percent: test_percent(&time),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(s: &str) -> Option<u64> {
        parse(s)?.passes()
    }

    #[test]
    fn styled_summary_accepts_only_consistent_totals_and_clock() {
        let summary = " Test Files  \x1b[32m2 passed\x1b[0m (2)\r\n Tests  4 passed | 1 expected fail | 2 skipped (7)\r\n Start at  12:03:04\r\n Duration  2.71s\r\n";
        assert_eq!(count(summary), Some(4));
        for (old, new) in [
            ("32m", "2J"),
            ("12:03", "12:60"),
            ("2.71s", "abc.45s"),
            ("1 expected fail", "1 skipped"),
            ("2 skipped", "4294967294 skipped"),
            ("4 passed", "4 failed"),
            ("Tests  ", "Tests bad "),
        ] {
            assert_eq!(count(&summary.replace(old, new)), None, "{new}");
        }
    }

    #[test]
    fn a_single_json_notice_may_follow_a_complete_summary() {
        let summary = " Test Files  2 passed (2)\n Tests  4 passed (4)\n Start at  12:03:04\n Duration  285ms (tests 4%)\n\n";
        let notice = "JSON report written to /work/QA reports/second.json\n";
        assert_eq!(count(&format!("{summary}{notice}")), Some(4));
        for tail in [
            "JSON report written to \n",
            "JSON report written to relative.json\n",
            "JSON report written to /work/test.json 1 error\n",
            "JSON report written to /work/\ttest.json\n",
            "JSON report written to /work/test.json\n1 error\n",
            "Tests 7 failed (7)\n\nJSON report written to /work/test.json\n",
        ] {
            assert_eq!(count(&format!("{summary}{tail}")), None, "{tail}");
        }
        assert_eq!(count(&format!("{summary}{notice}\n{notice}")), None);
        assert_eq!(count(&format!("{}\n{notice}", summary.trim_end())), None);
        assert_eq!(
            count(&format!(
                "{}{notice}",
                summary.replace("2 passed", "2 failed")
            )),
            None
        );
    }

    #[test]
    fn accept_default_performance_diagnostics_only_after_a_complete_report() {
        let summary = " Test Files  105 passed (105)\n Tests  1192 passed (1192)\n Start at  11:07:25\n Duration  7.82s (tests 20%)\n\n";
        let import = "Import  335 modules were evaluated 836 times · 3.67s total, 51% of tracked time\n  ~667ms faster with isolate: false — shared modules are evaluated once per worker instead of once per file\n  learn more: https://vitest.dev/guide/improving-performance#test-isolation";
        let isolate = "Isolate  105 workers spawned · ~70ms startup each (spawn + environment, per file)\n  at least ~7.27s faster with isolate: false — reuses workers across files instead of one per file";
        for tail in [import, isolate] {
            let full = format!("{summary}{tail}\n");
            assert_eq!(count(&full), Some(1192));
            assert_eq!(count(&(full + "1 error\n")), None);
        }
        assert_eq!(count(&format!("{summary}Import  incomplete\n")), None);
        assert_eq!(count(&format!("{summary}arbitrary error\n{isolate}")), None);
        assert_eq!(count(&format!("{summary}Tests 1 failed\n\n{import}")), None);
    }
}
