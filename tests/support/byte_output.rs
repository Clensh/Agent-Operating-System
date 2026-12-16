use super::{ci, workspace};
use serde_json::{Value, json};
use std::fs;

fn spec(cases: Value) -> Value {
    json!({"version":1,"steps":[
        {"id":"exports","suite":{"case_memory_mib":8,"cases":cases}},
        {"id":"after","after":["exports"],"argv":["touch","released"]}]})
}

#[test]
fn check_the_complete_binary_stream_without_logging_it_or_ignoring_the_exit_code() {
    let dir = workspace();
    let root = dir.path();
    let mut data = b"private-content".to_vec();
    data.resize(65536, b'a');
    data.extend([0, 10, 255]);
    data.resize(131072, b'b');
    data.extend([0, 9]);
    let n = data.len();
    let rules = json!({"length":n,"ops":"first-in=0+10,last-out=97..122+45,count-in=9..13+10+0,count=255",
        "equals":[65537,n,4,1]});
    let good = json!({"id":"good","argv":["cat","data"],"expect_bytes":rules});
    fs::write(root.join("data"), &data).unwrap();
    ci::write(root, spec(json!([good])));
    let plan = ci::invoke(root, &["plan"], true);
    assert_eq!(plan["steps"][0]["suite"]["stdout_checks"], 1);
    assert_eq!(plan["steps"][0]["suite"]["byte_operations"], 4);
    let ok = ci::invoke(root, &["run"], true);
    assert!(!ok.to_string().contains("private-content"));
    assert!(root.join("released").is_file());
    fs::remove_file(root.join("released")).unwrap();

    let mut bad = good.clone();
    bad["id"] = json!("bad");
    bad["expect_bytes"]["equals"][2] = json!(3);
    let mut fail = bad.clone();
    fail["id"] = json!("exit");
    fail["argv"] = json!(["sh", "-ec", "cat data; echo note >&2; exit 17"]);
    let mut short = good.clone();
    short["id"] = json!("short");
    short["expect_bytes"]["length"] = json!(n + 1);
    let mut long = good.clone();
    long["id"] = json!("long");
    long["expect_bytes"]["length"] = json!(n - 1);
    let empty = json!({"id":"empty","argv":["true"],
        "expect_bytes":{"length":0,"ops":"sum,min,count-out=2+5","equals":[0,255,0]}});
    ci::write(root, spec(json!([good, bad, fail, short, long, empty])));
    let result = ci::invoke(root, &["run", "--fresh"], false);
    assert!(!result.to_string().contains("private-content"));
    assert!(
        result["steps"][0]["stderr"]
            .as_str()
            .unwrap()
            .contains("note")
    );
    assert!(!root.join("released").exists());
    let suite = &result["steps"][0]["suite"];
    assert_eq!(suite["stdout_checks"], 6);
    assert_eq!(suite["passed"], 2);
    let rows = &suite["results"];
    assert_eq!(rows[0]["ok"], true);
    assert_eq!(
        rows[1]["stdout_check"]["byte_checks"],
        json!({"count":4,"first_failure":3})
    );
    assert!(rows[1]["stdout_check"]["first_difference"].is_null());
    assert_eq!(rows[1]["reason"], "stdout byte check 3 failed");
    assert_eq!(rows[2]["reason"], "exit status: 17");
    assert_eq!(rows[2]["stdout_check"]["byte_checks"]["first_failure"], 3);
    for (i, pos) in [(3, n + 1), (4, n)] {
        assert_eq!(rows[i]["stdout_check"]["actual_bytes"], n);
        assert_eq!(rows[i]["stdout_check"]["first_difference"], pos);
        assert_eq!(rows[i]["ok"], false);
    }
    assert_eq!(rows[5]["ok"], true);
}

#[test]
fn reject_ambiguous_checks_and_validate_discovered_cases_before_spawning_any_test() {
    let dir = workspace();
    let root = dir.path();
    let valid = json!({"length":1,"ops":"first-out=65..90+95","equals":[0]});
    let good = json!({"id":"one","argv":["sh","-ec","touch ran; printf A"],"expect_bytes":valid});
    let mut bad = good.clone();
    bad["id"] = json!("two");
    for value in [
        Value::Null,
        json!({"length":1,"ops":"sum","equals":[]}),
        json!({"length":1,"ops":"sum","equals":[65,65]}),
        json!({"length":1,"ops":"count-in=3++7","equals":[1]}),
        json!({"length":1,"ops":"sum","equals":[65],"other":true}),
        json!({"length":16777217,"ops":"sum","equals":[0]}),
    ] {
        bad["expect_bytes"] = value;
        ci::write(root, spec(json!([good, bad])));
        ci::invoke(root, &["plan"], false);
    }
    for case in [
        json!({"id":"a","runner":"python","expect_bytes":valid}),
        json!({"id":"a","argv":["true"],"report":"tap","expect_bytes":valid}),
        json!({"id":"a","argv":["true"],"fixture_access":"expect_stdout","expect_bytes":valid}),
    ] {
        let mut v = spec(json!([case]));
        v["steps"][0]["suite"]["fixture"] = json!({"max_mib":1,"argv":["true"]});
        ci::write(root, v);
        ci::invoke(root, &["plan"], false);
    }
    let mut discover = spec(Value::Null);
    discover["steps"][0]["suite"]["discover"] = json!(["cat", "cases"]);
    fs::write(root.join("cases"), json!([good, bad]).to_string()).unwrap();
    ci::write(root, discover);
    ci::invoke(root, &["run"], false);
    assert!(!root.join("ran").exists());
    fs::write(root.join("cases"), json!([good]).to_string()).unwrap();
    ci::invoke(root, &["run"], true);
    assert!(root.join("ran").exists());
}

#[test]
fn byte_rules_work_alongside_shared_inputs_private_changes_and_exact_comparisons() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    fs::create_dir(root).unwrap();
    let cache = dir.path().join("cache");
    fs::write(root.join("input"), b"ABC\n").unwrap();
    let mut document = spec(json!([
        {"id":"writer","argv":["sh","-ec",r#"printf x >> "$AOS_FIXTURE"; cat "$AOS_FIXTURE""#],
         "fixture_access":"private",
         "expect_bytes":{"length":5,"ops":"first-out=10+65..90","equals":[5]}},
        {"id":"reader","argv":["sh","-ec",r#"cat "$AOS_FIXTURE""#],"fixture_access":"read_only",
         "expect_bytes":{"length":4,"ops":"count=10,last-in=65..90+95","equals":[1,3]}},
        {"id":"exact","argv":["cat","input"],"fixture_access":"expect_stdout"}
    ]));
    document["steps"][0]["suite"]["fixture"] = json!({"path":"input","max_mib":1});
    ci::write(root, document.clone());
    let plan = ci::with_cache(root, &cache, &["plan"], true);
    let suite = &plan["steps"][0]["suite"];
    assert_eq!(suite["stdout_checks"], 3);
    assert_eq!(suite["byte_operations"], 3);
    assert_eq!(
        (suite["readers"].as_u64(), suite["writers"].as_u64()),
        (Some(1), Some(1))
    );
    let ok = ci::with_cache(root, &cache, &["run"], true);
    assert_eq!(ok["manifest_sha256"], plan["manifest_sha256"]);
    let suite = &ok["steps"][0]["suite"];
    assert_eq!(suite["passed"], 3);
    assert_eq!(suite["stdout_checks"], 3);
    assert_eq!(suite["fixture"]["stdout_checks"], 1);
    assert_eq!(fs::read(root.join("input")).unwrap(), b"ABC\n");
    fs::remove_file(root.join("released")).unwrap();

    document["steps"][0]["suite"]["cases"][1]["expect_bytes"]["equals"][1] = json!(4);
    ci::write(root, document);
    let bad = ci::with_cache(root, &cache, &["run"], false);
    assert_ne!(bad["manifest_sha256"], ok["manifest_sha256"]);
    assert_eq!(
        bad["steps"][0]["suite"]["results"][1]["stdout_check"]["byte_checks"]["first_failure"],
        2
    );
    assert!(!root.join("released").exists());
}
