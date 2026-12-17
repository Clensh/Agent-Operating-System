use serde_json::{Value, json};
use std::{
    io::Seek,
    path::Path,
    process::{Command, Output, Stdio},
};

fn run(cwd: &Path, args: &[&str], plan: Value) -> Output {
    command(cwd, "run", args, plan)
}

fn command(cwd: &Path, name: &str, args: &[&str], plan: Value) -> Output {
    // Invalid flags are rejected before the CLI reads stdin. Supply a
    // complete plan even when the child exits before a pipe could be written.
    let mut input = tempfile::tempfile().unwrap();
    serde_json::to_writer(&mut input, &plan).unwrap();
    input.rewind().unwrap();
    Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(cwd)
        .arg(name)
        .args(args)
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

#[test]
fn discovery_and_generic_calls_expose_read_only_tools_only() {
    let dir = tempfile::tempdir().unwrap();
    let schema = Command::new(env!("CARGO_BIN_EXE_aos"))
        .args(["tools", "host_resources"])
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(result["annotations"]["readOnlyHint"], true);
    let read = command(dir.path(), "call", &["host_resources"], json!({}));
    let answer: Value = serde_json::from_slice(&read.stdout).unwrap();
    assert!(answer["cpu_cores"].as_u64().unwrap() >= 1);
    let mut request = json!({"steps":[{"id":"a","argv":["touch","actual"]}]});
    let forecast = command(dir.path(), "call", &["plan_commands"], request.clone());
    let dry: Value = serde_json::from_slice(&forecast.stdout).unwrap();
    assert_eq!(dry["waves"], json!([["a"]]));
    request["apply"] = json!(true);
    assert!(
        !command(dir.path(), "call", &["plan_commands"], request)
            .status
            .success()
    );
    let attempted = command(
        dir.path(),
        "call",
        &["run"],
        json!({"steps":[{"id":"a","argv":["touch","actual"]}]}),
    );
    assert!(!attempted.status.success());
    assert!(!dir.path().join("actual").exists());
}

#[test]
fn preview_never_runs_commands_and_execution_respects_restrictions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let plan = json!({"parallelism":8,"steps":[
        {"id":"a","argv":["touch","actual"],"exclusive":"build-output"},
        {"id":"b","argv":["sh","-c","printf %s \"$GOMAXPROCS\""],"threads":1,"exclusive":"build-output"},
        {"id":"c","argv":["test","-f","actual"],"after":["a","b"]}
    ]});
    let separate = command(dir, "plan", &[], plan.clone());
    assert!(separate.status.success());
    let preview = run(dir, &["--plan"], plan.clone());
    assert!(preview.status.success());
    let result: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(result["waves"], json!([["a"], ["b"], ["c"]]));
    assert!(!dir.join("actual").exists());
    for args in [vec!["--plan", "--apply"], vec!["--dry-run"]] {
        let denied = run(dir, &args, plan.clone());
        assert!(!denied.status.success());
        assert!(String::from_utf8_lossy(&denied.stderr).contains("expected aos run"));
        assert!(!dir.join("actual").exists());
    }
    let output = run(dir, &[], plan);
    assert!(output.status.success());
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(actual["steps"][1]["stdout"], "1");
    assert_eq!(actual["peak_parallelism"], 1);
    assert!(dir.join("actual").is_file());
}

#[test]
fn invalid_reservation_on_a_later_step_does_not_run_first_step() {
    let dir = tempfile::tempdir().unwrap();
    for invalid in [
        json!({"threads":0}),
        json!({"memory_mib":0}),
        json!({"cpu_millicores":0}),
        json!({"cpu_millicores":100,"threads":2}),
        json!({"exclusive":"group/name"}),
    ] {
        let mut step = json!({"id":"b","argv":["true"]});
        step.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        let plan = json!({"steps":[{"id":"a","argv":["touch","effect"]},step]});
        assert!(!run(dir.path(), &[], plan).status.success());
        assert!(!dir.path().join("effect").exists());
    }
}

#[test]
fn plans_in_a_batch_compare_the_same_budget_without_sharing_failures() {
    let dir = tempfile::tempdir().unwrap();
    let mut calls = vec![
        json!({"tool":"workspace_capabilities"}),
        json!({"tool":"host_resources"}),
        json!({"tool":"plan_commands","arguments":{"steps":[{"id":"bad","argv": []}]}}),
    ];
    for i in 0..13 {
        calls.push(json!({"tool":"plan_commands","arguments":{"steps":[
            {"id":format!("cmd{i}"),"argv":["touch","should-not-run"],"memory_mib":16}
        ]}}));
    }
    for _ in 0..2 {
        let reply = command(dir.path(), "call", &["batch"], json!({"calls":calls}));
        assert!(reply.status.success());
        let reply: Value = serde_json::from_slice(&reply.stdout).unwrap();
        assert_eq!(reply["unique_calls"], 16);
        let entries = reply["results"].as_array().unwrap();
        let budget = entries[1]["result"]["local"].as_object().unwrap();
        assert_eq!(entries[0]["result"]["local"].as_object().unwrap(), budget);
        assert!(entries[2]["error"].is_string());
        for (i, row) in entries[3..].iter().enumerate() {
            assert_eq!(row["result"]["budget"].as_object().unwrap(), budget);
            assert_eq!(row["result"]["waves"], json!([[format!("cmd{i}")]]));
        }
    }
    assert!(!dir.path().join("should-not-run").exists());
}
