mod support;
use agent_os::{project::Index, tools::Toolset};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Stdio},
};
use support::git;

fn run(root: &Path, request: Value, expect: bool) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .arg("run")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(
        result.status.success(),
        expect,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    if result.stdout.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&result.stdout).unwrap()
    }
}

#[test]
fn command_graph_preserves_order_propagates_failures_and_drains_noisy_children() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        json!({"steps":[
            {"id":"bad","argv":["sh","-c","echo failure >&2; exit 13"]},
            {"id":"omit","argv":["touch","should-not-run"],"after":["bad"]},
            {"id":"skip","argv":["touch","should-not-run"],"after":["omit"]},
            {"id":"noisy","argv":["sh","-c","printf 'first'; head -c 102400 /dev/zero | tr '\\000' '-'; printf 'last'"]},
            {"id":"failed","argv":["no-such-aos-command"]},
            {"id":"hung","argv":["sh","-c","sleep 15 & wait"],"timeout_ms":40},
            {"id":"literal","argv":["printf","%s","$(touch should-not-run)"],"after":["noisy"]}
        ]}),
        false,
    );
    let rows = out["steps"].as_array().unwrap();
    assert_eq!(rows[0]["code"], 13);
    assert_eq!(rows[0]["stderr"], "failure\n");
    assert_eq!(rows[1]["blocked_by"], "bad");
    assert_eq!(rows[2]["blocked_by"], "omit");
    let text = rows[3]["stdout"].as_str().unwrap();
    assert!(text.starts_with("first") && text.len() < 8400 && text.ends_with("last"));
    assert_eq!(rows[3]["clipped"], true);
    assert_eq!(rows[4]["ok"], false);
    assert_eq!(rows[5]["reason"], "Time limit exceeded");
    assert_eq!(rows[6]["stdout"], "$(touch should-not-run)");
    assert!(!dir.path().join("should-not-run").exists());
}

#[test]
fn validate_every_step_before_any_command_starts() {
    let tmp = tempfile::tempdir().unwrap();
    symlink(tmp.path().parent().unwrap(), tmp.path().join("escape")).unwrap();
    for invalid in [
        json!({"after":["missing"]}),
        json!({"after":["b"]}),
        json!({"cwd":"escape"}),
        json!({"timeout_ms":0}),
        json!({"argv":[]}),
        json!({"id":"a"}),
        json!({"typo":1}),
    ] {
        let mut b = json!({"id":"b","argv":["true"]});
        b.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        let res = run(
            tmp.path(),
            json!({"steps":[{"id":"a","argv":["touch","effects"]},b]}),
            false,
        );
        assert!(res.is_null() && !tmp.path().join("effects").exists());
    }
    let valid = run(
        tmp.path(),
        json!({"steps":[{"id":"a","argv":["touch","effects"]},
        {"id":"b","argv":["test","-f","effects"],"after":["a"]}]}),
        true,
    );
    assert_eq!(valid["ok"], true);
}

#[test]
fn batch_coalesces_repeats_and_preserves_partial_success_without_granting_actions() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    fs::write(dir.path().join("x.go"), "package foo").unwrap();
    let mut t = Toolset::new(dir.path().into());
    let read = json!({"tool":"read_excerpt","arguments":{"path":"x.go"}});
    let args = json!({"calls":[{"tool":"project_map"},read,{"tool":"git_state"},
        {"tool":"run","arguments":{"steps":[{"id":"a","argv":["touch","effects"]}]}},read,
        {"tool":"read_excerpt","arguments":{"path":".env"}}]});
    let response = t.call("batch", &args).unwrap();
    let rows = response["results"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0]["result"]["files"], 1);
    assert_eq!(rows[1], rows[4]);
    assert!(rows[2]["result"].is_object());
    assert_eq!(response["unique_calls"], 5);
    assert!(
        rows[3]["error"].is_string()
            && rows[5]["error"].is_string()
            && !dir.path().join("effects").exists()
    );
    assert!(
        t.call("batch", &json!({"calls":[{"tool":"batch"}]}))
            .is_err()
    );
    assert!(t.call("batch", &json!({"calls":vec![read;17]})).is_err());
    fs::write(dir.path().join("x.go"), "package changed").unwrap();
    assert_eq!(
        t.call("batch", &args).unwrap()["results"][1]["result"]["lines"][0],
        "package changed"
    );
}

#[test]
fn edit_reviews_one_version_and_preserves_permissions_without_cascading() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init", "-q"]);
    fs::create_dir(p.join("src")).unwrap();
    let path = "src/demo.sh";
    let file = p.join(path);
    let content = "#! /bin/sh\r\necho aaa\r\necho second\r\n";
    fs::write(&file, content).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
    let index = Index::load(p).unwrap();
    let before = index.context(path).unwrap().sha256;
    let request = json!({"path":path,"expected_sha256":before,"changes":[
        {"old":"second","new":"last"},{"old":"aaa","new":"second"}]});
    let preview = index.edit(request.clone(), false).unwrap();
    assert_eq!(preview["original_lines"], json!([2, 3]));
    assert_eq!(fs::read_to_string(&file).unwrap(), content);
    let done = index.edit(request.clone(), true).unwrap();
    assert_eq!(done["after_sha256"], preview["after_sha256"]);
    assert_eq!(done["after_sha256"], index.context(path).unwrap().sha256);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "#! /bin/sh\r\necho second\r\necho last\r\n"
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o750
    );
    assert!(
        index
            .edit(request, true)
            .unwrap_err()
            .to_string()
            .contains("file changed")
    );
    assert_eq!(fs::read_dir(p.join("src")).unwrap().count(), 1);
}

#[test]
fn conflicting_ambiguous_linked_and_busy_edits_leave_original_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init", "-q"]);
    let file = p.join("main");
    fs::write(&file, "aaa bb").unwrap();
    let index = Index::load(p).unwrap();
    let hash = index.context("main").unwrap().sha256;
    let edit = |changes: Value| {
        index.edit(
            json!({"path":"main","expected_sha256":hash,"changes":changes}),
            true,
        )
    };
    assert!(
        edit(json!([{"old":"aa","new":"xx"}]))
            .unwrap_err()
            .to_string()
            .contains("ambiguous")
    );
    assert!(
        edit(json!([{"old":"aaa","new":"x"},{"old":"a bb","new":"y"}]))
            .unwrap_err()
            .to_string()
            .contains("overlap")
    );
    let changes = json!([{"old":"aaa","new":"xx"}]);
    let busy = fs::File::open(&file).unwrap();
    busy.try_lock().unwrap();
    assert!(
        edit(changes.clone())
            .unwrap_err()
            .to_string()
            .contains("another edit")
    );
    busy.unlock().unwrap();
    drop(busy);
    fs::hard_link(&file, p.join("also")).unwrap();
    assert!(edit(changes.clone()).is_err());
    fs::remove_file(&file).unwrap();
    symlink("also", &file).unwrap();
    assert!(edit(changes).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "aaa bb");
}
