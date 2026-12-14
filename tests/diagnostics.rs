mod support;
use agent_os::tools::Toolset;
use serde_json::json;
use std::fs;

#[test]
fn diagnostics_group_log_positions_ignore_external_frames_and_bind_current_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    for file in ["main.rs", "a file.py", "page.ts", "App.cs"] {
        fs::write(root.join("src").join(file), "abc\nbad();\nother\n").unwrap();
    }
    fs::write(root.join(".env"), "PRIVATE").unwrap();
    let mut t = Toolset::new(root.to_owned());
    let log = format!(
        "\x1b[31merror[E9999]\x1b[0m: DO_NOT_ECHO\n --> src/main.rs:2:8\n\
        File \"{}/src/a file.py\", line 3, in call\n\
        src/App.cs(2,7): warning CS1000: DO_NOT_ECHO\n\
        at test (src/page.ts:1:12)\n\
        src/App.cs(2,7): warning CS1000: repeated\n\
        /unrelated/app.c:2:5: error: secret\n\
        ../oops.py:1\n.env:1\nsrc/main.rs:90\n",
        root.display()
    );
    let reply = t.call("build_diagnostics", &json!({"log":log})).unwrap();
    let hits = reply["locations"].as_array().unwrap();
    assert_eq!(hits.len(), 5);
    assert_eq!(hits[0]["kind"], "error");
    assert_eq!(hits[0]["column"], 8);
    assert_eq!(hits[0]["source"], "bad();");
    assert_eq!(hits[1]["kind"], "frame");
    assert_eq!(hits[2]["occurrences"], 2);
    assert_eq!(hits[2]["kind"], "warning");
    assert_eq!(hits[3]["path"], "src/page.ts");
    assert!(hits[4]["source"].is_null());
    assert_eq!(reply["unavailable"], 1);
    assert_eq!(reply["ignored"], 3);
    for marker in ["DO_NOT_ECHO", "PRIVATE", "secret", ".env", "unrelated"] {
        assert!(!reply.to_string().contains(marker));
    }
    fs::write(root.join("src/main.rs"), "abc\nnew();\n").unwrap();
    assert!(
        t.call(
            "read_excerpt",
            &json!({"path":"src/main.rs","expected_sha256":hits[0]["sha256"]})
        )
        .is_err()
    );
    assert!(
        t.call("build_diagnostics", &json!({"log":log,"job_id":"not-used"}))
            .is_err()
    );
    assert!(
        t.call("build_diagnostics", &json!({"log":"x".repeat(96*1024+1)}))
            .is_err()
    );
}
