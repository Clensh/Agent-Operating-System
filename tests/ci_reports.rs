#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::json;
use std::fs;

#[test]
fn pytest_requires_a_final_success_summary_and_counts_only_passes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // An earlier printed example must not mask a missing or failed summary.
    let config = json!({"version":1,"steps":[{
        "id":"py","memory_mib":64,"suite":{"case_memory_mib":32,
        "cases":[{"id":"algebra","report":"pytest","argv":["cat","log"]}]}
    }]});
    write(root, config);
    let path = root.join("log");
    fs::write(
        &path,
        "... [100%]\n17 passed, 2 skipped, 1 warning in 0.21s\n",
    )
    .unwrap();
    let data = invoke(root, &["run"], true);
    assert_eq!(data["steps"][0]["suite"]["reported_tests"], 17);
    for last in [
        "1 failed, 17 passed in 0.31s",
        "2 skipped in 0.01s",
        "aborted",
    ] {
        fs::write(&path, format!("17 passed in 0.31s\n{last}\n")).unwrap();
        let data = invoke(root, &["run"], false);
        assert_eq!(data["steps"][0]["ok"], false);
    }
}

#[test]
fn vitest_counts_passes_from_the_final_complete_summary_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let spec = |cmd: Vec<&str>| {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"js","memory_mib":64,"suite":{"case_memory_mib":32,
                "cases":[{"id":"frontend","report":"vitest","argv":cmd}]}
            }]}),
        );
    };
    let path = root.join("log");
    let summary = " Test Files  2 passed (2)\n      Tests  4 passed | 1 skipped | 1 todo (6)\n   Start at  10:53:28\n   Duration  128ms (transform 52%, import 26%, worker 12%, tests 10%)\n\n";
    spec(vec!["cat", "log"]);
    fs::write(&path, format!("Tests 999 passed (999)\n{summary}")).unwrap();
    let result = invoke(root, &["run", "--fresh"], true);
    assert_eq!(result["steps"][0]["suite"]["reported_tests"], 4);
    for last in [
        summary.replace("4 passed", "1 failed | 3 passed"),
        summary.replace("2 passed", "1 failed | 1 passed"),
        summary.replace("1 todo (6)", "1 todo (5)"),
        summary.replace("Start at", "Errors  1 error\n   Start at"),
        summary.replace("Duration", "Interrupted"),
        format!("{summary}log after completion\n"),
    ] {
        fs::write(&path, format!("{summary}{last}")).unwrap();
        let data = invoke(root, &["run", "--fresh"], false);
        assert_eq!(data["steps"][0]["ok"], false);
    }
    fs::write(&path, summary).unwrap();
    spec(vec!["sh", "-c", "cat log && exit 1"]);
    assert_eq!(invoke(root, &["run"], false)["steps"][0]["ok"], false);
}

#[test]
fn single_command_requires_a_positive_summary_and_a_clean_exit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let step = |cmd: Vec<&str>| {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"site","report":"pytest","argv":cmd,"memory_mib":40
            }]}),
        );
    };
    step(vec!["cat", "status"]);
    let path = root.join("status");
    fs::write(&path, "16 passed, 1 skipped in 4.38s\n").unwrap();
    assert_eq!(
        invoke(root, &["plan"], true)["steps"][0]["report"],
        "pytest"
    );
    let result = invoke(root, &["run"], true);
    assert_eq!(result["steps"][0]["reported_tests"], 16);
    for last in ["0 passed in 1.00s", "4 skipped in 0.02s", "interrupted"] {
        fs::write(&path, last).unwrap();
        let data = invoke(root, &["run"], false);
        assert!(data["steps"][0]["reported_tests"].is_null());
        assert_eq!(data["steps"][0]["ok"], false);
    }
    fs::write(&path, "16 passed in 1.00s\n").unwrap();
    step(vec!["sh", "-c", "cat status; exit 1"]);
    assert!(invoke(root, &["run"], false)["steps"][0]["reported_tests"].is_null());
}

#[test]
fn do_not_ignore_a_report_on_an_incompatible_step() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for invalid in [
        json!({"argv":["true"],"report":null}),
        json!({"runner":"rust","report":"tap"}),
        json!({"suite":{"case_memory_mib":32,"cases":[{"id":"a","argv":["true"]}]},"report":"tap"}),
    ] {
        let mut step = invalid;
        step["id"] = json!("bad");
        write(root, json!({"version":1,"steps":[step]}));
        invoke(root, &["plan"], false);
    }
}

#[test]
fn report_file_and_case_failures_independently_even_when_the_child_fails() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A worker cleanup hook can fail a file after every test body passed.
    let log = " Test Files  2 failed | 1 passed (3)\n      Tests  8 passed | 1 skipped (9)\n   Start at  21:30:08\n   Duration  2.71s (tests 83%, transform 17%)\n";
    fs::write(root.join("log"), log).unwrap();
    for status in ["0", "1"] {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"site","report":"vitest","argv":["sh","-ec",format!("cat log; exit {status}")]
            }]}),
        );
        let result = invoke(root, &["run", "--fresh"], false);
        let step = &result["steps"][0];
        assert_eq!(step["ok"], false);
        assert!(step.get("reported_tests").is_none());
        let stats = &step["vitest"];
        assert_eq!(stats["files"]["failed"], 2);
        assert_eq!(stats["tests"]["passed"], 8);
        assert_eq!(stats["tests"]["failed"], 0);
        assert_eq!(stats["tests"]["skipped"], 1);
    }
    fs::write(
        root.join("log"),
        log.replace("8 passed", "7 passed | 1 failed"),
    )
    .unwrap();
    let run = invoke(root, &["run", "--fresh"], false);
    assert!(run["steps"][0].get("vitest").is_none());
}

#[test]
fn unhandled_errors_and_leaks_fail_an_otherwise_green_summary() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"ui","report":"vitest","argv":["cat","log"]
        }]}),
    );
    let run = |extra: &str, ok| {
        let log = format!(
            "Test Files  2 passed (2)\nTests  8 passed (8)\n{extra}\nStart at  12:00:00\nDuration  800ms\n"
        );
        fs::write(root.join("log"), log).unwrap();
        invoke(root, &["run", "--fresh"], ok)["steps"][0].clone()
    };
    let failed = run(
        "Type Errors  3 failed\nErrors  1 error\nLeaks  2 leaks",
        false,
    );
    assert_eq!(failed["vitest"]["tests"]["passed"], 8);
    assert_eq!(failed["vitest"]["type_errors"], 3);
    assert_eq!(failed["vitest"]["errors"], 1);
    assert_eq!(failed["vitest"]["leaks"], 2);
    assert!(failed.get("reported_tests").is_none());
    assert_eq!(run("Type Errors  no errors", true)["reported_tests"], 8);
    for invalid in [
        "Errors  2 error",
        "Errors  1 error\nErrors  1 error",
        "Type Errors  0 failed",
        "Errors  1 error\nType Errors  no errors",
    ] {
        assert!(run(invalid, false).get("vitest").is_none());
    }
}
