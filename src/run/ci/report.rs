//! Verify an explicitly requested test report. Only successful exits count.
mod capture;
mod junit;
pub(super) use capture::Capture;
pub(super) use junit::{Inventory, MAX_CASE_SECONDS, MAX_CASES};
mod observed;
mod request;
pub(super) use request::Reporter;
mod vitest;
pub(super) use observed::{Counts as Partial, Observed};
use serde::{Deserialize, Serialize};
use vitest::Breakdown;

#[derive(Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Format {
    Junit,
    Libtest,
    Pytest,
    Vitest,
    Unittest,
    Tap,
}

const MISSING: &str = "Test process exited successfully without the requested test summary";

/// Keep terminal, console and SSH presentation consistent. A teardown
/// failure can leave every individual assertion green.
pub(super) fn detail(step: &serde_json::Value) -> Option<String> {
    if let Some(record) = step.get("junit") {
        return junit::detail(record);
    }
    let Some(record) = step.get("vitest") else {
        return Partial::deserialize(step.get("vitest_partial")?)
            .ok()
            .map(|n| n.detail());
    };
    let report = Breakdown::deserialize(record).ok()?;
    let t = report.tests;
    let files = report.files.failed;
    let plural = |n| if n == 1 { "" } else { "s" };
    let mut parts = vec![format!("{} passed", t.passed)];
    if t.failed > 0 || files > 0 {
        parts.push(format!("{} failed test{}", t.failed, plural(t.failed)));
    }
    if files > 0 {
        parts.push(format!("{files} failed file{}", plural(files)));
    }
    for (n, label) in [
        (report.errors, "unhandled error"),
        (report.type_errors, "type error"),
        (report.leaks, "leak"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {label}{}", plural(n)));
        }
    }
    for (n, label) in [
        (t.skipped, "skipped"),
        (t.todo, "todo"),
        (
            t.expected_fail,
            if t.expected_fail == 1 {
                "expected failure"
            } else {
                "expected failures"
            },
        ),
    ] {
        if n > 0 {
            parts.push(format!("{n} {label}"));
        }
    }
    if let Some(percent) = report.test_percent {
        parts.push(format!("{percent}% of tracked time in tests"));
    }
    Some(parts.join(" · "))
}

#[derive(Default)]
pub(super) struct Checked {
    count: Option<u64>,
    vitest: Option<Breakdown>,
    junit: Option<junit::Summary>,
}

impl Checked {
    pub(super) fn record(self, page: &mut serde_json::Value) -> Option<u64> {
        if let Some(stats) = self.junit {
            page["junit"] = serde_json::json!(stats);
        }
        if let Some(stats) = self.vitest {
            page["vitest"] = serde_json::json!(stats);
        }
        if let Some(count) = self.count {
            page["reported_tests"] = count.into();
        }
        self.count
    }
}

impl Reporter {
    // A failed process can supply useful diagnostics but never a pass count.
    // Suites require a positive aggregate. Single commands stand on their own.
    pub(super) async fn check(
        self,
        output: &mut crate::command::Output,
        single: bool,
        file: Option<Capture>,
        dir: &std::path::Path,
    ) -> Checked {
        let mut checked = if output.ok
            && let Some(file) = file
        {
            match file.collect(dir).await {
                Ok(summary) => Checked {
                    count: Some(summary.passed()),
                    junit: Some(summary),
                    ..Default::default()
                },
                Err(e) => {
                    output.ok = false;
                    output.reason = format!("JUnit report rejected. {e}");
                    return Checked::default();
                }
            }
        } else {
            self.format().read(&output.stdout, &output.stderr)
        };
        let count = checked.count.take();
        if !output.ok {
            return checked;
        }
        if let Some(n) = count
            && (n != 0 || !single)
        {
            if let Some(reason) = self.discrepancy(n, &checked) {
                output.ok = false;
                output.reason = reason;
            } else {
                checked.count = Some(n);
            }
        } else {
            output.ok = false;
            output.reason = match (count, &checked.vitest) {
                (Some(0), _) => "Test reporter returned zero tests",
                (_, Some(_)) => "Vitest reported a failure or no passing tests",
                _ => MISSING,
            }
            .into();
        }
        checked
    }
}

impl Format {
    #[cfg(test)]
    fn count(self, stdout: &str, stderr: &str) -> Option<u64> {
        self.read(stdout, stderr).count
    }

    fn read(self, stdout: &str, stderr: &str) -> Checked {
        let value = match self {
            Self::Junit => return Checked::default(),
            Self::Pytest => {
                return Checked {
                    count: pytest(stdout),
                    ..Default::default()
                };
            }
            Self::Vitest => {
                let vitest = vitest::parse(stdout);
                return Checked {
                    count: vitest.as_ref().and_then(Breakdown::passes),
                    vitest,
                    ..Default::default()
                };
            }
            Self::Libtest => stdout.lines().rev().find_map(|s| {
                s.strip_prefix("test result: ok. ")?
                    .split_once(" passed;")
                    .map(|(n, _)| n)
            }),
            Self::Tap => stdout.lines().rev().find_map(|s| s.strip_prefix("# pass ")),
            Self::Unittest => stderr.lines().rev().find_map(|line| {
                let mut fields = line.strip_prefix("Ran ")?.split_whitespace();
                let count = fields.next()?;
                (matches!(fields.next()?, "test" | "tests") && fields.next()? == "in")
                    .then_some(count)
            }),
        };
        // Never allow an untrusted count to overflow the aggregate.
        Checked {
            count: value.and_then(decimal).map(u64::from),
            ..Default::default()
        }
    }
}

// pytest writes a final line of comma-separated outcomes in plain terminal
// mode. Accept only that line. A captured test can print an earlier example.
fn pytest(stdout: &str) -> Option<u64> {
    let line = stdout
        .trim_end()
        .lines()
        .next_back()?
        .trim()
        .trim_matches('=')
        .trim();
    let (stats, duration) = line.rsplit_once(" in ")?;
    if !pytest_time(duration) {
        return None;
    }
    let mut passed = None;
    for entry in stats.split(", ") {
        let (n, kind) = entry.split_once(' ')?;
        let n = decimal(n)?;
        match kind {
            "passed" if passed.is_none() => passed = Some(n),
            "skipped" | "deselected" | "xfailed" | "xpassed" | "warning" | "warnings" => {}
            _ => return None,
        }
    }
    passed.map(u64::from)
}

fn decimal(input: &str) -> Option<u32> {
    if input.bytes().all(|c| c.is_ascii_digit()) {
        input.parse().ok()
    } else {
        None
    }
}

fn pytest_time(input: &str) -> bool {
    // At one minute the same duration also appears as (H:MM:SS).
    let secs = if let Some((secs, suffix)) = input.split_once(" (") {
        let Some(clock) = suffix.strip_suffix(')') else {
            return false;
        };
        let mut fields = clock.split(':');
        let pair = |s: &str| s.len() == 2 && decimal(s).is_some_and(|n| n < 60);
        if fields.next().and_then(decimal).is_none()
            || !fields.next().is_some_and(pair)
            || !fields.next().is_some_and(pair)
            || fields.next().is_some()
        {
            return false;
        }
        secs
    } else {
        input
    };
    seconds(secs)
}

fn seconds(input: &str) -> bool {
    input
        .strip_suffix('s')
        .and_then(|v| v.split_once('.'))
        .is_some_and(|(whole, frac)| {
            decimal(whole).is_some() && frac.len() == 2 && decimal(frac).is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_native_final_summaries_and_reject_missing_counts() {
        assert_eq!(
            Format::Libtest.count("test result: ok. 8 passed; 0 failed; 1 ignored;\n", ""),
            Some(8)
        );
        assert_eq!(
            Format::Unittest.count("", "Ran 1 test in 0.021s\n\nOK"),
            Some(1)
        );
        assert_eq!(Format::Tap.count("# pass 0\n# pass 5\n", ""), Some(5));
        assert_eq!(Format::Unittest.count("Ran 3 tests in 0.3s", ""), None);
        assert_eq!(Format::Libtest.count("running 2 tests", ""), None);
    }

    #[test]
    fn pytest_handles_long_runs_and_rejects_misleading_success_text() {
        assert_eq!(
            pytest("==== 11 passed, 1 xfailed in 71.06s (0:01:11) ====\n\n"),
            Some(11)
        );
        for text in [
            "2 passed in 1.00s\n1 error in 1.01s",
            "2 passed, 3 passed in 1.00s",
            "1 passed in tests",
            "5 passed in 10.01s (1:12)",
            "4294967296 passed in 0.00s",
            "1 passed in 0.03s trailing",
            "test 1 passed in 0.02s",
            "1 passed, 1 error in 2.01s",
        ] {
            assert_eq!(pytest(text), None, "{text}");
        }
    }
}
