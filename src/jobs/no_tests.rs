//! Catch explicit empty-suite results even when a native runner exits zero.
//! Never infer that all work was empty from a truncated multi-suite log.
use super::Task;

pub(crate) fn validate(task: Task, output: &mut crate::command::Output) {
    // Older unittest versions exit successfully on an empty discovery.
    // Newer versions use status 5. Preserve every unrelated process error.
    if !output.ok && !(task == Task::TestPython && output.code == Some(5)) {
        return;
    }
    let stdout = if matches!(task, Task::TestPython | Task::TestZig) {
        &output.stderr
    } else {
        &output.stdout
    };
    if let Some(reason) = rejection(task, stdout, output.clipped) {
        output.ok = false;
        output.reason = reason.into();
    }
}

fn rejection(task: Task, stdout: &str, clipped: bool) -> Option<&'static str> {
    let empty = match task {
        // Zig can reuse the execution result separately from compilation.
        // Its successful cached-only build has no fresh test count.
        Task::TestZig => {
            if stdout.lines().any(|line| {
                line.contains("run test ") && line.split_ascii_whitespace().any(|s| s == "cached")
            }) {
                return Some(
                    "Zig reused a test result. Set run.has_side_effects = true on addRunArtifact in build.zig to execute every run.",
                );
            }
            let passed = stdout
                .lines()
                .rev()
                .find(|line| line.starts_with("Build Summary: "))
                .and_then(|line| {
                    line.split(';').find_map(|field| {
                        let n = field.trim().strip_suffix(" tests passed")?;
                        n.split_once('/')?.0.parse::<u64>().ok()
                    })
                });
            match passed {
                Some(n) => n == 0,
                None => {
                    return Some(
                        "Zig did not report a fresh test count. Use addRunArtifact with has_side_effects = true or configure a custom argv.",
                    );
                }
            }
        }
        Task::TestPerl => stdout
            .lines()
            .rev()
            .take(6)
            .any(|s| s.trim() == "Result: NOTESTS"),
        Task::TestPython => stdout
            .lines()
            .rev()
            .take(6)
            .any(|s| s.starts_with("Ran 0 tests in ")),
        // We select Node's TAP reporter explicitly. Its final summary is at
        // the end of stdout, preserved by bounded capture even for large runs.
        Task::TestNode => match stdout
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("# pass ")?.parse::<u64>().ok())
        {
            Some(passed) => passed == 0,
            None => return Some("Node did not report a final TAP pass count."),
        },
        Task::TestRust if !clipped => {
            let mut summaries = 0;
            for line in stdout.lines().map(str::trim).filter(|s| !s.is_empty()) {
                if line.starts_with("test result: ok. 0 passed; 0 failed;") {
                    summaries += 1;
                } else if line != "running 0 tests" {
                    // A custom harness or any other suite could have run tests.
                    return None;
                }
            }
            summaries > 0
        }
        Task::TestGo if !clipped => {
            let mut lines = stdout
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .peekable();
            lines.peek().is_some()
                && lines.all(|s| s.starts_with('?') && s.ends_with("[no test files]"))
        }
        _ => false,
    };
    empty.then_some(
        "No passing tests were discovered. Check the runner, test names and skip settings.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zig_requires_a_fresh_execution_even_with_a_cached_compiler() {
        let header = "Build Summary: 3/3 steps succeeded; 1/1 tests passed\n";
        let compiler = "   +- compile test debug native cached 38ms MaxRSS:39M\n";
        assert!(
            rejection(
                Task::TestZig,
                &format!("{header}+- run test 1 pass (1 total) 11ms\n{compiler}"),
                false
            )
            .is_none()
        );
        for text in [
            "Build Summary: 3/3 steps succeeded\ntest success\n+- run test cached\n",
            "Build Summary: 3/3 steps succeeded; 0/1 tests passed; 1 skipped\n",
            &format!("{header}+- run test cached\n{compiler}"),
        ] {
            assert!(rejection(Task::TestZig, text, false).is_some());
        }
    }

    #[test]
    fn no_tests_in_one_package_does_not_invalidate_other_suites() {
        let rust = "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored;\n";
        let go = "?   pkg/first   [no test files]\n";
        for (task, empty, another) in [
            (
                Task::TestRust,
                rust,
                "running 1 test\n.\ntest result: ok. 1 passed; 0 failed;",
            ),
            (Task::TestGo, go, "ok pkg/other 0.02s"),
        ] {
            assert!(rejection(task, empty, false).is_some());
            assert!(rejection(task, empty, true).is_none());
            assert!(rejection(task, &format!("{empty}{another}"), false).is_none());
        }
        assert!(rejection(Task::TestNode, "# tests 3\n# pass 0\n# skipped 3\n", false).is_some());
        assert!(rejection(Task::TestNode, "# pass 0\n# pass 1\n", true).is_none());
        assert!(rejection(Task::TestTypescript, "", false).is_none());
    }
}
