mod support;

use agent_os::{project::patch, tools::Toolset};
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

#[test]
fn preview_rejects_hidden_targets_and_never_partially_applies_a_stale_plan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    for path in ["src/function.py", "test.py", ".env", "local.log"] {
        fs::write(root.join(path), "result = delta()\n").unwrap();
    }
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    symlink("test.py", root.join("link")).unwrap();
    let mut tools = Toolset::once(root.to_path_buf());
    let first = "src/function.py";
    let digest = &tools.call("file_context", &json!({"path":first})).unwrap()["sha256"];
    let edit = |path: &str| json!({"path":path,"expected_sha256":digest,"changes":[{"old":"delta()","new":"total()"}]});
    let plan = |second: &str| json!({"edits":[edit(first),edit(second)]});
    for name in [first, "../test.py", "link", ".env", "local.log"] {
        assert!(patch(root, plan(name), true).is_err());
    }
    let input = plan("test.py");
    let forecast = tools.call("preview_edits", &input).unwrap();
    assert_eq!(forecast, patch(root, input.clone(), false).unwrap());
    assert_eq!(forecast["applied"], false);
    let mut invalid = input.clone();
    invalid["apply"] = json!(true);
    assert!(tools.call("preview_edits", &invalid).is_err());
    let second = root.join("test.py");
    let lock = fs::File::open(&second).unwrap();
    lock.try_lock().unwrap();
    assert!(patch(root, input.clone(), true).is_err());
    lock.unlock().unwrap();
    fs::write(&second, "concurrent\n").unwrap();
    assert!(patch(root, input.clone(), true).is_err());
    assert_eq!(fs::read_to_string(&second).unwrap(), "concurrent\n");
    assert_eq!(
        fs::read_to_string(root.join(first)).unwrap(),
        "result = delta()\n"
    );
    fs::write(&second, "result = delta()\n").unwrap();
    let result = patch(root, input, true).unwrap();
    for i in 0..2 {
        let row = &result["files"][i];
        assert_eq!(row["applied"], true);
        assert_eq!(row["after_sha256"], forecast["files"][i]["after_sha256"]);
        assert_eq!(
            fs::read_to_string(root.join(row["path"].as_str().unwrap())).unwrap(),
            "result = total()\n"
        );
    }
    for dir in [root.to_path_buf(), root.join("src")] {
        assert!(!fs::read_dir(dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".aos-edit-")
        }));
    }
}
