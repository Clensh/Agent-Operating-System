use super::{ci, workspace};
use serde_json::{Value, json};
use std::fs;

fn spec(cases: Value) -> Value {
    json!({"version":1,"steps":[{"id":"api","memory_mib":90,
        "threads":"auto","suite":{"case_memory_mib":12,
        "fixture":{"path":"gold.json","max_mib":1},"cases":cases}}]})
}

fn emit(name: &str) -> Value {
    json!({"id":name,"fixture_access":"expect_json","argv":["sh","-ec",
      r#"test -z "$AOS_FIXTURE";cat "$1""#,"emit",name]})
}

#[test]
fn structural_checks_are_private_and_reject_duplicate_members_or_silent_rounding() {
    let dir = workspace();
    let root = dir.path();
    let reference = r#"{"n":9007199254740993,"phrase":"kept-private","ids":[1,2]}"#;
    let reordered = r#"{ "ids":[ 1, 2 ],"phrase":"kept\u002dprivate","\u006e":9007199254740993 }"#;
    let cases = json!([emit("ordered"), emit("other")]);
    let recipe = spec(cases);
    ci::write(root, recipe);
    let plan = ci::invoke(root, &["plan"], true);
    let suite = &plan["steps"][0]["suite"];
    assert_eq!(suite["stdout_checks"], 2);
    assert!(suite["json_check"]["shared_mib"].as_u64().unwrap() >= 2);
    assert!(suite["json_check"]["stream_mib"].as_u64().unwrap() >= 1);
    fs::write(root.join("gold.json"), reference).unwrap();
    fs::write(root.join("ordered"), reference).unwrap();
    fs::write(root.join("other"), reordered).unwrap();
    let run = ci::invoke(root, &["run", "--fresh"], true);
    let tested = &run["steps"][0]["suite"];
    assert_eq!(tested["fixture"]["copies"], 0);
    assert_eq!(tested["fixture"]["json_index"]["values"], 6);
    assert_eq!(tested["passed"], 2);
    assert!(!run.to_string().contains("kept-private"));
    assert_eq!(
        tested["results"][1]["stdout_check"]["actual_bytes"],
        reordered.len()
    );
    assert!(tested["results"][1]["stdout_check"]["first_difference"].is_null());
    for bad in [
        reordered.replace("993", "992"),
        reordered.replace("1, 2", "2, 1"),
        reordered.replace("]", "],\"n\":9007199254740993"),
        format!("{reordered}x"),
    ] {
        fs::write(root.join("other"), bad).unwrap();
        let failure = ci::invoke(root, &["run"], false);
        assert!(!failure.to_string().contains("kept-private"));
        let failed = &failure["steps"][0]["suite"];
        assert_eq!(failed["passed"], 1);
        assert!(
            failed["results"][1]["stdout_check"]["first_difference"]
                .as_u64()
                .unwrap()
                > 0
        );
    }
}

#[test]
fn invalid_expected_json_and_unaffordable_indexes_cannot_launch_test_commands() {
    let dir = workspace();
    let root = dir.path();
    let case = json!({"id":"write","fixture_access":"expect_json","argv":["touch","started"]});
    let mut recipe = spec(json!([case.clone()]));
    for bad in [
        json!([{"id":"test","runner":"python","fixture_access":"expect_json"}]),
        json!([{"id":"tap","argv":["true"],"fixture_access":"expect_json","report":"tap"}]),
        json!([case,{"id":"stream","argv":["true"],"fixture_access":"expect_lines"}]),
    ] {
        ci::write(root, spec(bad));
        assert!(ci::invoke(root, &["plan"], false).is_null());
    }
    fs::write(
        root.join("gold.json"),
        r#"{"key":"private-phrase","\u006bey":null}"#,
    )
    .unwrap();
    ci::write(root, recipe.clone());
    ci::invoke(root, &["plan"], true);
    let failure = ci::invoke(root, &["run"], false);
    assert!(!failure.to_string().contains("private-phrase"));
    assert!(
        failure["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("duplicate")
    );
    assert!(!root.join("started").exists());
    recipe["steps"][0]["memory_mib"] = json!(20);
    ci::write(root, recipe.clone());
    assert!(ci::invoke(root, &["plan"], false).is_null());
    let suite = recipe["steps"][0]["suite"].as_object_mut().unwrap();
    let cases = suite.remove("cases").unwrap();
    suite.insert(
        "discover".into(),
        json!(["printf", "%s", cases.to_string()]),
    );
    suite.insert(
        "fixture".into(),
        json!({"argv":["touch","made"],"max_mib":1}),
    );
    ci::write(root, recipe);
    let failed = ci::invoke(root, &["run"], false);
    assert!(
        failed["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("memory_mib")
    );
    assert!(!root.join("made").exists());
    assert!(!root.join("started").exists());
}

#[test]
fn oversized_output_is_drained_and_nonzero_exit_still_fails() {
    let dir = workspace();
    let root = dir.path();
    fs::write(root.join("gold.json"), "true").unwrap();
    let large = json!({"id":"large","fixture_access":"expect_json",
        "argv":["sh","-ec","printf true; head -c 2097152 /dev/zero; touch drained"]});
    let exit = json!({"id":"exit","fixture_access":"expect_json","argv":["sh","-c","printf true; exit 7"]});
    let mut at_limit = b"true".to_vec();
    at_limit.resize(1 << 20, b' ');
    fs::write(root.join("limit"), at_limit).unwrap();
    ci::write(root, spec(json!([large, exit, emit("limit")])));
    let run = ci::invoke(root, &["run"], false);
    let checked = &run["steps"][0]["suite"]["results"];
    assert!(root.join("drained").exists());
    assert_eq!(checked[0]["stdout_check"]["actual_bytes"], 2097156);
    assert_eq!(checked[0]["stdout_check"]["first_difference"], 1048577);
    assert_eq!(checked[1]["ok"], false);
    assert!(checked[1]["stdout_check"]["first_difference"].is_null());
    assert_eq!(checked[2]["ok"], true);
    assert_eq!(checked[2]["stdout_check"]["actual_bytes"], 1048576);
}

fn frame(data: &[u8]) -> Vec<u8> {
    let mut packet = (data.len() as u32).to_be_bytes().to_vec();
    packet.extend_from_slice(data);
    packet
}

fn session(bytes: &[u8], count: &str) -> std::process::Output {
    run_session(bytes, count, false)
}

fn run_session(bytes: &[u8], count: &str, sequence: bool) -> std::process::Output {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = workspace();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(dir.path())
        .args(["ci", "assert-json", count, "1"])
        .args(sequence.then_some("--sequence"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An invalid command or frame can make the reader exit early.
    let _ = child.stdin.take().unwrap().write_all(bytes);
    child.wait_with_output().unwrap()
}

#[test]
fn one_session_reports_each_assertion_and_never_forgets_a_failed_case() {
    let gold = frame(br#"{"note":"private-test-value","n":1}"#);
    let same = frame(br#"{"n":1,"note":"private-test-value"}"#);
    let miss = frame(br#"{"n":2,"note":"private-test-value"}"#);
    let clean = session(&[&gold[..], &same, &gold].concat(), "2");
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    assert_eq!(clean.stdout, b"ready 1\nok 1\nok 2\n");
    let result = session(&[&gold[..], &same, &miss, &same].concat(), "3");
    assert!(!result.status.success());
    assert_eq!(result.stdout, b"ready 1\nok 1\ndifferent 2 6\nok 3\n");
    assert!(!String::from_utf8_lossy(&result.stderr).contains("private-test-value"));
}

#[test]
fn an_incomplete_extra_or_oversized_frame_fails_the_session() {
    let gold = frame(b"0");
    let two = [&gold[..], &gold].concat();
    for data in [
        gold.clone(),
        two[..two.len() - 1].to_vec(),
        [&two[..], b"\0"].concat(),
        [&gold[..], &u32::MAX.to_be_bytes()].concat(),
        [&frame(b"invalid")[..], &gold].concat(),
    ] {
        assert!(!session(&data, "1").status.success());
    }
    assert!(!session(&gold, "0").status.success());
}

#[test]
fn a_sequence_checks_each_expected_result_in_order_and_rejects_the_wrong_count() {
    let gold = frame(br#"[{"a":[1,2],"b":true},42,[],{"x":"1","y":1}]"#);
    let first = frame(br#"{"b":true,"a":[1,2]}"#);
    let last = frame(br#"{"y":1,"x":"1"}"#);
    let valid = [&gold[..], &first, &frame(b"42"), &frame(b"[]"), &last].concat();
    let result = run_session(&valid, "4", true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"ready 1\nok 1\nok 2\nok 3\nok 4\n");
    let wrong = [&gold[..], &first, &frame(b"[]"), &frame(b"42"), &last].concat();
    let result = run_session(&wrong, "4", true);
    assert!(!result.status.success());
    assert_eq!(
        result.stdout,
        b"ready 1\nok 1\ndifferent 2 1\ndifferent 3 1\nok 4\n"
    );
    for bad in [&gold[..], &frame(b"42"), &frame(b"{}"), &frame(b"[]")] {
        let result = run_session(bad, "3", true);
        assert!(result.stdout.is_empty());
        assert!(!result.status.success());
    }
}
