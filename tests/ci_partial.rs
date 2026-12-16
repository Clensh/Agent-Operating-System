#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::{Value, json};
use std::fs;

fn spec(root: &std::path::Path, command: &str, limit: u64) {
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"site", "memory_mib":64, "timeout_ms":limit,
            "argv":["sh","-c",command], "report":"vitest"
        }]}),
    );
}

fn partial(step: &Value) -> &Value {
    assert_eq!(step["ok"], false);
    assert!(step.get("reported_tests").is_none());
    assert!(step.get("vitest").is_none());
    let partial = &step["vitest_partial"];
    assert_eq!(partial["files"], 3);
    assert_eq!(partial["listed"], 18);
    assert_eq!(partial["failed_files"], 2);
    assert_eq!(partial["failed_tests"], 2);
    assert_eq!(partial["skipped"], 1);
    assert_eq!(partial["todo"], 1);
    assert_eq!(partial["longest_ms"], 971);
    assert_eq!(partial["file_ms"], 1068);
    assert!(!partial.to_string().contains("hidden"));
    partial
}

const LINES: &str = concat!(
    " ✓ |unit| hidden.test.ts (11 tests | 1 skipped | 1 todo) 97ms\n",
    " ❯ |browser| demo.test.ts (7 tests | 2 failed) 971ms\n",
    "   × should handle a failure 9ms\n",
    " ❯ |browser| setup.test.ts (0 test)\n",
);

#[test]
fn partial_file_reports_survive_a_deadline_without_turning_into_passes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("out"), LINES).unwrap();
    spec(root, "cat out; cat out >&2; sleep 6", 550);
    let data = invoke(root, &["run", "--fresh"], false);
    let step = &data["steps"][0];
    assert_eq!(step["reason"], "Time limit exceeded");
    assert_eq!(partial(step)["limited"], false);
}

#[test]
fn observed_lines_are_never_a_replacement_for_the_reporter() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("out"), LINES).unwrap();
    spec(root, "cat out; cat out >&2; exit 0", 5000);
    partial(&invoke(root, &["run"], false)["steps"][0]);

    let complete =
        " Test Files  1 passed (1)\n Tests  1 passed (1)\n Start at  13:01:00\n Duration  82ms\n";
    fs::write(root.join("out"), format!("{LINES}{complete}")).unwrap();
    let step = &invoke(root, &["run"], true)["steps"][0];
    assert_eq!(step["reported_tests"], 1);
    assert!(step.get("vitest_partial").is_none());
    spec(root, "cat out; exit 1", 5000);
    let failed = &invoke(root, &["run"], false)["steps"][0];
    assert_eq!(failed["vitest"]["files"]["passed"], 1);
    assert!(failed.get("reported_tests").is_none());
    assert!(failed.get("vitest_partial").is_none());
}

#[test]
fn bulk_output_cannot_erase_the_counts_or_extend_the_scan_budget() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let raw = format!("{LINES}{}\n{LINES}", "x".repeat(900_000));
    fs::write(root.join("out"), raw).unwrap();
    spec(root, "cat out", 5000);
    let data = invoke(root, &["run", "--fresh"], false);
    let step = &data["steps"][0];
    assert_eq!(step["clipped"], true);
    assert_eq!(partial(step)["limited"], true);
    write(
        root,
        json!({"version":1,"steps":[{"id":"plain","argv":["cat","out"]}]}),
    );
    let step = &invoke(root, &["run"], true)["steps"][0];
    assert!(step.get("vitest_partial").is_none());
}
