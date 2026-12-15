use super::{ci, workspace};
use serde_json::{Value, json};
use std::fs;

fn spec(cases: Value) -> Value {
    json!({"version":1,"steps":[{"id":"inventory","memory_mib":64,
        "threads":"auto","suite":{"case_memory_mib":12,
        "fixture":{"argv":["sh","-ec","cp expected \"$AOS_FIXTURE\"; touch made"],"max_mib":1},
        "cases":cases}}]})
}

fn emit(file: &str, access: &str) -> Value {
    json!({"id":file,"fixture_access":access,"argv":["sh","-ec",
        r#"test -z "$AOS_FIXTURE";cat "$1""#,"emit",file]})
}

#[test]
fn unordered_streams_keep_duplicate_counts_and_compare_every_byte() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    let cache = dir.path().join("cache");
    fs::create_dir(root).unwrap();
    // Two consumers see different permutations. One record straddles the read buffer.
    let long = vec![b'x'; 65536];
    let expected = [b"secret\0\0a\nb\0secret\0\xff\0" as &[u8], &long, b"\0"].concat();
    let other = [b"\xff\0" as &[u8], &long, b"\0a\nb\0secret\0secret\0\0"].concat();
    fs::write(root.join("expected"), &expected).unwrap();
    fs::write(root.join("other"), &other).unwrap();
    fs::write(root.join("again"), &other).unwrap();
    let nul = |file| emit(file, "expect_nul");
    ci::write(
        root,
        spec(json!([nul("expected"), nul("again"), nul("other")])),
    );
    let plan = ci::invoke(root, &["plan"], true);
    assert_eq!(plan["steps"][0]["suite"]["stdout_checks"], 3);
    assert_eq!(
        plan["steps"][0]["suite"]["record_check"],
        json!({"separator":"nul","shared_mib":25,"stream_mib":5})
    );
    assert!(!root.join("made").exists());
    let run = ci::with_cache(root, &cache, &["run"], true);
    let suite = &run["steps"][0]["suite"];
    assert_eq!(suite["fixture"]["copies"], 0);
    assert_eq!(
        suite["fixture"]["record_index"],
        json!({"separator":"nul","records":6,"distinct":5})
    );
    assert_eq!(suite["passed"], 3);
    assert!(!run.to_string().contains("secret"));
    for result in suite["results"].as_array().unwrap() {
        let c = &result["stdout_check"];
        assert_eq!(
            c["records"],
            json!({"separator":"nul","expected":6,"matched":6})
        );
        assert_eq!(c["first_difference"], Value::Null);
        assert_eq!(c["actual_bytes"], expected.len());
    }
    fs::write(
        root.join("extra"),
        [b"secret\0secret\0secret\0" as &[u8], &long, &long, &long].concat(),
    )
    .unwrap();
    fs::write(root.join("unknown"), b"secret\0a\rb\0").unwrap();
    fs::write(root.join("missing"), b"\0\xff\0").unwrap();
    fs::write(root.join("partial"), b"secret\0secret").unwrap();
    fs::write(root.join("empty"), b"").unwrap();
    ci::write(
        root,
        spec(json!([
            nul("extra"),
            nul("unknown"),
            nul("missing"),
            nul("partial"),
            nul("empty"),
            nul("again"),
            emit("other", "expect_stdout")
        ])),
    );
    let bad = ci::with_cache(root, &cache, &["run", "--fresh"], false);
    let suite = &bad["steps"][0]["suite"];
    assert_eq!(suite["passed"], 1);
    assert_eq!(suite["finished"], 7);
    for (row, (offset, n)) in [(15, 2), (8, 1), (4, 2), (8, 1), (1, 0)]
        .into_iter()
        .enumerate()
    {
        let result = &suite["results"][row];
        let name = result["id"].as_str().unwrap();
        assert_eq!(result["stdout_check"]["first_difference"], offset);
        assert_eq!(result["stdout_check"]["records"]["matched"], n);
        assert_eq!(
            result["stdout_check"]["actual_bytes"],
            fs::metadata(root.join(name)).unwrap().len()
        );
    }
    assert_eq!(suite["results"][6]["stdout_check"]["first_difference"], 1);
    assert!(!bad.to_string().contains("secret"));
}

#[test]
fn discovery_checks_record_limits_before_running_the_fixture() {
    let dir = workspace();
    let root = &dir.path().join("repo");
    let cache = dir.path().join("cache");
    let lines = emit("rows", "expect_lines");
    let mut recipe = spec(json!([lines]));
    ci::write(root, recipe.clone());
    fs::write(root.join("expected"), b"same\r\n\0\n\nsame\r\n").unwrap();
    fs::write(root.join("rows"), b"\nsame\r\nsame\r\n\0\n").unwrap();
    let run = ci::with_cache(root, &cache, &["run"], true);
    assert_eq!(
        run["steps"][0]["suite"]["results"][0]["stdout_check"]["records"]["matched"],
        4
    );
    fs::remove_file(root.join("made")).unwrap();
    for invalid in [
        json!([lines, emit("paths", "expect_nul")]),
        json!([{"id":"test","runner":"python","fixture_access":"expect_lines"}]),
        json!([{"id":"tap","argv":["true"],"report":"tap","fixture_access":"expect_nul"}]),
    ] {
        ci::write(root, spec(invalid));
        assert!(ci::invoke(root, &["plan"], false).is_null());
    }
    recipe["steps"][0]["memory_mib"] = json!(24);
    ci::write(root, recipe.clone());
    assert!(ci::invoke(root, &["plan"], false).is_null());
    let suite = recipe["steps"][0]["suite"].as_object_mut().unwrap();
    let cases = suite.remove("cases").unwrap();
    suite.insert(
        "discover".into(),
        json!(["printf", "%s", cases.to_string()]),
    );
    ci::write(root, recipe.clone());
    let fail = ci::with_cache(root, &cache, &["run"], false);
    assert!(
        fail["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("memory_mib")
    );
    assert!(!root.join("made").exists());
    recipe["steps"][0]["memory_mib"] = json!(64);
    ci::write(root, recipe);
    for bad in [vec![b'a'], [vec![b'a'; 65537], vec![b'\n']].concat()] {
        fs::write(root.join("expected"), bad).unwrap();
        let fail = ci::with_cache(root, &cache, &["run"], false);
        assert!(
            fail["steps"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("record")
        );
    }
}
