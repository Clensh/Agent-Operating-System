//! Bound diagnostics once per suite, retain every group outcome in
//! declaration order, and keep parser checks separate from process success.
use super::spec::{Case, Reporter};
use crate::command::Output;
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Duration;

impl Reporter {
    fn count(self, stdout: &str, stderr: &str) -> Option<u64> {
        let value = match self {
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
        }?;
        // Never allow an untrusted count to overflow the aggregate.
        value.parse::<u32>().ok().map(u64::from)
    }
}

pub(super) struct Outcomes {
    results: Vec<Value>,
    pub costs: Vec<u64>,
    pub waits: Vec<usize>,
    pub passed: usize,
    pub reported: Option<u64>,
    first_failure: Option<(usize, Option<u64>)>,
    stdout_checks: u64,
    ok_log: String,
    bad_log: String,
    clipped: bool,
    pub peak: usize,
    pub cpu_hints: usize,
}

fn append(log: &mut String, text: &str) -> bool {
    let remaining = 8192usize.saturating_sub(log.len());
    if text.len() <= remaining {
        log.push_str(text);
        return false;
    }
    log.push_str(&text[..text.floor_char_boundary(remaining)]);
    true
}

impl Outcomes {
    pub fn new(count: usize) -> Self {
        Self {
            results: vec![Value::Null; count],
            costs: vec![0; count],
            waits: Vec::new(),
            passed: 0,
            reported: None,
            first_failure: None,
            stdout_checks: 0,
            ok_log: String::new(),
            bad_log: String::new(),
            clipped: false,
            peak: 0,
            cpu_hints: 0,
        }
    }

    pub fn record(
        &mut self,
        idx: usize,
        case: &Case,
        elapsed: Duration,
        result: Result<Output>,
        delay: impl FnOnce() -> Option<u64>,
    ) -> bool {
        let (cost, command_ms, comparing) = result
            .as_ref()
            .map(|out| (out.cost, out.elapsed_ms, out.stdout_check.is_some()))
            .unwrap_or_default();
        let mut row = json!({"id":case.id,"elapsed_us":elapsed.as_micros()});
        let mut difference = None;
        let (mut ok, mut reason, stdout, stderr) = match result {
            Ok(out) => {
                if let Some(check) = out.stdout_check {
                    self.stdout_checks += 1;
                    // Preserve the command failure when it also returned
                    // partial output. The case retains both diagnostics.
                    if out.code == Some(0) {
                        difference = check.first_difference;
                    }
                    row["stdout_check"] = json!(check);
                }
                self.clipped |= out.clipped;
                (out.ok, out.reason, out.stdout, out.stderr)
            }
            Err(err) => (false, format!("{err:#}"), String::new(), String::new()),
        };
        let mut count = None;
        if let Some(reporter) = case.report
            && ok
        {
            count = reporter.count(&stdout, &stderr);
            if let Some(n) = count {
                *self.reported.get_or_insert(0) += n;
            } else {
                ok = false;
                reason =
                    "Test process exited successfully without the requested test summary".into();
            }
        }
        row["ok"] = json!(ok);
        if let Some(ms) = cost.cpu_ms {
            row["cpu_ms"] = json!(ms);
        }
        if let Some(us) = cost.cpu_us {
            row["cpu_us"] = json!(us);
        }
        if let Some(kib) = cost.peak_rss_kib {
            row["peak_rss_kib"] = json!(kib);
        }
        if let Some(n) = count {
            row["reported_tests"] = json!(n);
        }
        let log = if ok {
            self.passed += 1;
            &mut self.ok_log
        } else {
            self.first_failure.get_or_insert((idx, difference));
            row["reason"] = json!(&reason[..reason.floor_char_boundary(240)]);
            &mut self.bad_log
        };
        if !ok || !stdout.is_empty() || !stderr.is_empty() {
            for part in [&format!("\n  [{}] {reason}\n", case.id), &stdout, &stderr] {
                self.clipped |= append(log, part);
            }
        }
        self.results[idx] = row;
        self.costs[idx] = (elapsed.as_micros().div_ceil(1000) as u64).max(1);
        // The worker can be comparing a large stream while the child blocks.
        let waiting = ok
            && !comparing
            && super::super::history::waiting_after(elapsed.as_micros(), command_ms, cost, delay);
        if waiting {
            self.waits.push(idx);
        }
        waiting
    }

    pub fn failure<'a>(&self, cases: &'a [Case]) -> Option<(&'a str, Option<u64>)> {
        self.first_failure
            .map(|(i, byte)| (cases[i].id.as_str(), byte))
    }

    pub fn finish(
        mut self,
        cases: &[Case],
        discovery: Duration,
        execution: Duration,
        increases: usize,
        learned: bool,
    ) -> Value {
        let mut missed = 0;
        for (row, case) in self.results.iter_mut().zip(cases) {
            if row.is_null() {
                missed += 1;
                *row = json!({"id":case.id,"ok":false,"skipped":true,"reason":"Suite deadline reached"});
            }
        }
        let slowest = self
            .results
            .iter()
            .filter_map(|row| Some((row["elapsed_us"].as_u64()?, row)))
            .max_by_key(|&(us, _)| us)
            .map(|(_, row)| row);
        let failure = self.failure(cases);
        let reason = if missed > 0 {
            "Suite deadline reached"
        } else if self.passed != cases.len() {
            "One or more test groups failed"
        } else if self.reported == Some(0) {
            "Test reporters returned zero tests"
        } else {
            "All test groups passed"
        };
        json!({
            "ok":self.passed==cases.len() && self.reported!=Some(0),
            "reason":reason,"stdout":self.ok_log,"stderr":self.bad_log,"clipped":self.clipped,
            "suite":{
                "groups":cases.len(),"finished":cases.len()-missed,"passed":self.passed,"skipped":missed,
                "reported_tests":self.reported,"first_failure":failure.map(|(name, _)|name),
                "first_difference":failure.and_then(|(_,byte)| byte),"stdout_checks":self.stdout_checks,
                "discovery_ms":discovery.as_millis(),"execution_ms":execution.as_millis(),
                "peak_parallelism":self.peak,"adaptive_increases":increases,"learned":learned,
                "slowest":slowest,"results":self.results
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_native_final_summaries_and_reject_missing_counts() {
        assert_eq!(
            Reporter::Libtest.count("test result: ok. 8 passed; 0 failed; 1 ignored;\n", ""),
            Some(8)
        );
        assert_eq!(
            Reporter::Unittest.count("", "Ran 1 test in 0.021s\n\nOK"),
            Some(1)
        );
        assert_eq!(Reporter::Tap.count("# pass 0\n# pass 5\n", ""), Some(5));
        assert_eq!(Reporter::Unittest.count("Ran 3 tests in 0.3s", ""), None);
        assert_eq!(Reporter::Libtest.count("running 2 tests", ""), None);
    }
}
