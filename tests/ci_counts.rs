#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::json;
use std::fs;

#[test]
fn pinned_counts_apply_to_both_steps_and_suite_groups() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let input = |count, files, listed| {
        write(
            root,
            json!({"version":1,"steps":[
                {"id":"web","argv":["cat","summary"],"report":{
                  "format":"vitest","expected":4,"files":files,"listed":listed
                }},
                {"id":"python","memory_mib":64,"suite":{"case_memory_mib":32,
                 "cases":[{"id":"api","argv":["cat","py"],"report":{"format":"pytest","expected":count}}]}}
            ]}),
        );
    };
    fs::write(root.join("summary"), " Test Files  2 passed (2)\n      Tests  4 passed | 1 skipped (5)\n   Start at  10:53:28\n   Duration  128ms\n").unwrap();
    fs::write(root.join("py"), "4 passed, 1 skipped in 0.25s\n").unwrap();
    input(4, 2, 5);
    let ok = invoke(root, &["run", "--fresh"], true);
    assert_eq!(ok["steps"][0]["reported_tests"], 4);
    assert_eq!(ok["steps"][1]["suite"]["reported_tests"], 4);

    for (count, files, listed, reason) in [(3, 1, 5, "files"), (5, 2, 6, "listed")] {
        input(count, files, listed);
        let result = invoke(root, &["run", "--fresh"], false);
        let web = &result["steps"][0];
        let api = &result["steps"][1]["suite"]["results"][0];
        assert_eq!(web["ok"], false);
        assert!(web["reason"].as_str().unwrap().contains(reason));
        assert_eq!(web["vitest"]["tests"]["passed"], 4);
        assert!(web.get("reported_tests").is_none());
        assert_eq!(api["ok"], false);
        assert!(api["reason"].as_str().unwrap().contains("expected"));
        assert!(api.get("reported_tests").is_none());
    }
}
