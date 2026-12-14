mod support;
use agent_os::tools::Toolset;
use serde_json::json;
use std::{fs, os::unix::fs::symlink};
use support::git;

#[test]
fn line_ranges_and_blame_share_one_digest_and_omit_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let path = "a[1] name.rs";
    let file = root.join(path);
    let code = format!("first\r\n{}\r\nthird\r\nfour\r\n", "🫐".repeat(401));
    fs::write(&file, &code).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "test"]);
    fs::write(&file, code.replace("third", "edited")).unwrap();
    let mut tools = Toolset::once(root.to_owned());
    let request = json!({"path":path,"ranges":[{"start":4},{"start":1,"end":2},{"start":2}]});
    let ranges = tools.call("read_ranges", &request).unwrap();
    let lines = ranges["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["text"], "first");
    assert_eq!(lines[1]["text"].as_str().unwrap().chars().count(), 400);
    assert_eq!(lines[2]["line"], 4);
    assert_eq!(ranges["truncated_lines"], json!([2]));
    let blame = json!({"path":path,"start":2,"limit":2,"expected_sha256":ranges["sha256"]});
    let origins = tools.call("git_line_history", &blame).unwrap();
    assert!(origins["lines"][0]["revision"].is_string());
    assert!(origins["lines"][1]["revision"].is_null());
    assert_eq!(origins["next"], 4);
    assert!(!origins.to_string().contains("@"));
    fs::write(&file, &code).unwrap();
    assert!(tools.call("git_line_history", &blame).is_err());
    let mut stale = request.clone();
    stale["expected_sha256"] = ranges["sha256"].clone();
    assert!(tools.call("read_ranges", &stale).is_err());
    for r in [
        json!({"start":0}),
        json!({"start":5}),
        json!({"start":1,"end":81}),
        json!({"start":3,"end":2}),
    ] {
        assert!(
            tools
                .call("read_ranges", &json!({"path":path,"ranges":[r]}))
                .is_err()
        );
    }
}

#[test]
fn staged_and_working_hunks_bind_cursor_to_path_scope_and_patch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let path = "src/-.ts";
    let file = root.join(path);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(&file, "one\ntwo\nthree\nfour\nfive\n").unwrap();
    fs::write(root.join("src/.env"), "PRIVATE").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "test"]);
    fs::write(&file, "stage\ntwo\nthree\nfour\nfive\n").unwrap();
    git(root, &["add", path]);
    fs::write(&file, "stage\nA\nthree\nfour\nB\n").unwrap();
    let mut tools = Toolset::once(root.to_owned());
    let first = tools
        .call("git_hunks", &json!({"path":path,"limit":1}))
        .unwrap();
    assert_eq!(first["total_hunks"], 2);
    assert_eq!(first["hunks"][0]["new_start"], 2);
    assert_eq!(first["hunks"][0]["before"], json!(["two"]));
    assert_eq!(first["hunks"][0]["after"], json!(["A"]));
    let more = json!({"path":path,"offset":first["next"],"expected_patch":first["patch_sha256"]});
    let last = tools.call("git_hunks", &more).unwrap();
    assert_eq!(last["hunks"][0]["after"], json!(["B"]));
    let stage = json!({"path":path,"scope":"staged"});
    let staged = tools.call("git_hunks", &stage).unwrap();
    assert_eq!(staged["hunks"][0]["after"], json!(["stage"]));
    assert_ne!(staged["patch_sha256"], first["patch_sha256"]);
    fs::remove_file(file).unwrap();
    assert!(tools.call("git_hunks", &more).is_err());
    let removed = tools.call("git_hunks", &json!({"path":path})).unwrap();
    assert_eq!(removed["status"], "deleted");
    assert_eq!(removed["hunks"][0]["new_lines"], 0);
    symlink("../other", root.join("link")).unwrap();
    git(root, &["add", "link"]);
    fs::write(root.join("src/.env"), "PRIVATE changed").unwrap();
    for p in ["src", "src/.env", "../escape"] {
        assert!(tools.call("git_hunks", &json!({"path":p})).is_err());
    }
    assert!(
        tools
            .call("git_hunks", &json!({"path":"link","scope":"staged"}))
            .is_err()
    );
}
