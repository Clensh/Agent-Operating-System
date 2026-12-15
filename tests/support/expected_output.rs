use super::{ci, workspace};
use serde_json::{Value, json};
use std::fs;

fn spec(cases: Value) -> Value {
    json!({"version":1,"steps":[
        {"id":"generate","suite":{"case_memory_mib":8,
            "fixture":{"argv":["sh","-ec","cp expected \"$AOS_FIXTURE\"; touch made"],"max_mib":1},
            "cases":cases}},
        {"id":"after","after":["generate"],"argv":["touch","finished"]}]})
}

#[test]
fn verify_binary_streams_without_publishing_output_or_passing_the_reference() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    fs::create_dir(root).unwrap();
    let cache = dir.path().join("cache");
    let marker = b"private application output";
    let mut expected = marker.to_vec();
    expected.extend((0..400_123).map(|i| (i % 251) as u8));
    let n = expected.len();
    fs::write(root.join("expected"), &expected).unwrap();
    let emit = |name: &str, file: &str, code: u8| {
        json!({"id":name,"fixture_access":"expect_stdout",
        "argv":["sh","-ec",r#"test -z "$AOS_FIXTURE"; echo diagnostic >&2; cat "$1"; exit "$2""#,
        "emit",file,code.to_string()]})
    };
    let good = spec(json!([
        emit("first", "expected", 0),
        emit("other", "expected", 0)
    ]));
    ci::write(root, good);
    let plan = ci::invoke(root, &["plan"], true);
    assert_eq!(plan["steps"][0]["suite"]["stdout_checks"], 2);
    assert!(!root.join("made").exists());
    let first = ci::with_cache(root, &cache, &["run"], true);
    let step = &first["steps"][0];
    assert!(root.join("finished").is_file());
    assert_eq!(step["suite"]["fixture"]["copies"], 0);
    assert_eq!(step["suite"]["fixture"]["stdout_checks"], 2);
    assert!(!first.to_string().contains("private application output"));
    assert!(first.to_string().contains("diagnostic"));
    assert_eq!(step["clipped"], false);
    for row in step["suite"]["results"].as_array().unwrap() {
        assert_eq!(
            row["stdout_check"],
            json!({"actual_bytes":n,"expected_bytes":n,"first_difference":null})
        );
    }
    fs::remove_file(root.join("finished")).unwrap();

    fs::write(root.join("short"), &expected[..n - 1]).unwrap();
    expected[131072] ^= 1;
    fs::write(root.join("changed"), &expected).unwrap();
    expected[131072] ^= 1;
    expected.push(0);
    fs::write(root.join("long"), &expected).unwrap();
    ci::write(
        root,
        spec(json!([
            emit("edit", "changed", 0),
            emit("missing", "short", 0),
            emit("extra", "long", 0),
            emit("error", "expected", 17),
            emit("good", "expected", 0)
        ])),
    );
    let second = ci::with_cache(root, &cache, &["run", "--fresh"], false);
    let suite = &second["steps"][0]["suite"];
    assert_eq!(suite["passed"], 1);
    assert_eq!(suite["finished"], 5);
    assert!(!root.join("finished").exists());
    assert!(!second.to_string().contains("private application output"));
    let results = &suite["results"];
    let failure = results
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == suite["first_failure"])
        .unwrap();
    assert_eq!(
        suite["first_difference"],
        failure["stdout_check"]["first_difference"]
    );
    assert_eq!(suite["stdout_checks"], 5);
    for (i, (byte, actual)) in [(131073, n), (n, n - 1), (n + 1, n + 1)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            results[i]["stdout_check"],
            json!({"actual_bytes":actual,"expected_bytes":n,"first_difference":byte})
        );
        assert!(
            results[i]["reason"]
                .as_str()
                .unwrap()
                .contains(&format!("byte {byte}"))
        );
    }
    assert_eq!(results[3]["reason"], "exit status: 17");
    assert_eq!(results[4]["ok"], true);
}

#[test]
fn expected_output_requires_a_fixture_and_a_single_unambiguous_command() {
    let dir = workspace();
    let root = dir.path();
    fs::write(root.join("expected"), "data").unwrap();
    for case in [
        json!({"id":"native","runner":"python","fixture_access":"expect_stdout"}),
        json!({"id":"report","argv":["cat","expected"],"report":"tap","fixture_access":"expect_stdout"}),
    ] {
        let config = spec(json!([case]));
        ci::write(root, config);
        assert!(ci::invoke(root, &["plan"], false).is_null());
        assert!(!root.join("made").exists());
    }
    let mut config =
        spec(json!([{"id":"missing","argv":["cat","expected"],"fixture_access":"expect_stdout"}]));
    config["steps"][0]["suite"]
        .as_object_mut()
        .unwrap()
        .remove("fixture");
    ci::write(root, config);
    assert!(ci::invoke(root, &["plan"], false).is_null());
}

#[test]
fn one_reference_slot_covers_streams_but_never_a_discovered_copy() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    let cache = dir.path().join("cache");
    fs::create_dir(root).unwrap();
    fs::write(root.join("expected"), "match").unwrap();
    let mut recipe =
        spec(json!([{"id":"echo","argv":["printf","match"],"fixture_access":"expect_stdout"}]));
    let step = &mut recipe["steps"][0];
    step["suite"]["fixture"]["scratch"] = json!(true);
    step["scratch_mib"] = json!(1);
    ci::write(root, recipe.clone());
    let run = ci::with_cache(root, &cache, &["run"], true);
    let suite = &run["steps"][0]["suite"];
    assert_eq!(suite["fixture"]["copies"], 0);
    assert_eq!(suite["results"][0]["stdout_check"]["actual_bytes"], 5);
    fs::remove_file(root.join("made")).unwrap();
    let suite = recipe["steps"][0]["suite"].as_object_mut().unwrap();
    let cases = suite.remove("cases").unwrap();
    suite.insert(
        "discover".into(),
        json!(["printf", "%s", cases.to_string()]),
    );
    ci::write(root, recipe.clone());
    assert_eq!(ci::with_cache(root, &cache, &["run"], true)["ok"], true);
    fs::remove_file(root.join("made")).unwrap();
    recipe["steps"][0]["suite"]["discover"] =
        json!(["printf", "%s", r#"[{"id":"writer","argv":["true"]}]"#]);
    ci::write(root, recipe);
    let failed = ci::with_cache(root, &cache, &["run"], false);
    assert!(
        failed["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("scratch_mib")
    );
    assert!(!root.join("made").exists());
}

#[test]
fn the_command_must_succeed_even_when_stdout_matches_or_comparison_finishes_first() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    fs::create_dir(root).unwrap();
    fs::write(root.join("expected"), "yes").unwrap();
    let tests = spec(json!([
        {"id":"timeout","argv":["sh","-ec","printf yes; exec 1>&-; exec sleep 10"],
          "timeout_ms":60,"fixture_access":"expect_stdout"},
        {"id":"exit","argv":["sh","-ec","printf no; exit 19"],"fixture_access":"expect_stdout"},
        {"id":"empty","argv":["true"],"fixture_access":"expect_stdout"},
        {"id":"success","argv":["printf","yes"],"fixture_access":"expect_stdout"}
    ]));
    ci::write(root, tests);
    let output = ci::with_cache(root, &dir.path().join("cache"), &["run"], false);
    let suite = &output["steps"][0]["suite"];
    assert_eq!(suite["finished"], 4);
    assert_eq!(suite["passed"], 1);
    let rows = &suite["results"];
    assert_eq!(rows[0]["reason"], "Time limit exceeded");
    assert_eq!(rows[1]["reason"], "exit status: 19");
    assert_eq!(rows[1]["stdout_check"]["first_difference"], 1);
    assert_eq!(
        rows[2]["stdout_check"],
        json!({"actual_bytes":0,"expected_bytes":3,"first_difference":1})
    );
    assert_eq!(rows[3]["ok"], true);
    assert!(!root.join("finished").exists());
}
