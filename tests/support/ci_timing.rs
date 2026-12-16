use super::ci;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

fn directory(cache: &Path) -> PathBuf {
    let folder = cache.join("agent-os/ci-v1/timings");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .unwrap();
    folder
}

#[test]
fn previous_waits_are_advisory_for_a_matching_graph_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let cache = dir.path().join("private");
    let manifest = json!({"version":1,"parallelism":2,"steps":[
        {"id":"long","argv":["sh","-ec","echo run > long; test ! -f fail"],"estimate_ms":900,"memory_mib":8},
        {"id":"timer","argv":["touch","timer"],"estimate_ms":200,"memory_mib":8}
    ]});
    ci::write(&root, manifest.clone());
    let run = |args: &[&str], ok| ci::with_cache(&root, &cache, args, ok);
    let plain = run(&["plan"], true);
    assert_eq!(plain["priority"], json!(["long", "timer"]));
    assert!(!cache.exists());

    // Inject deterministic advisory timings. No wall-clock threshold
    // should decide whether a test passes on a busy CI runner.
    let mut sha = Sha256::new();
    sha.update(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    sha.update(plain["manifest_sha256"].as_str().unwrap().as_bytes());
    let key = format!("{:x}", sha.finalize());
    let folder = directory(&cache);
    let record = folder.join(&key[..2]);
    for invalid in [json!([2]), json!([1, 0]), json!([1, 1])] {
        fs::write(
            &record,
            json!({"key":key,"costs_ms":[0,0],"waits":invalid}).to_string(),
        )
        .unwrap();
        let preview = run(&["plan"], true);
        assert_eq!(preview["priority"], plain["priority"]);
        assert_eq!(preview["steps"], plain["steps"]);
    }
    let prior = json!({"key":key,"costs_ms":[0,0],"waits":[1]}).to_string();
    fs::write(&record, &prior).unwrap();
    let warm = run(&["plan"], true);
    assert_eq!(warm["priority"], json!(["timer", "long"]));
    assert_eq!(warm["steps"][1]["previous_wait"], true);
    assert_eq!(warm["steps"][1]["estimate_ms"], 200);
    assert!(!root.join("timer").exists());
    let fresh = run(&["run", "--fresh"], true);
    assert_eq!(fresh["priority"], plain["priority"]);
    assert!(fresh["steps"][1]["previous_wait"].is_null());
    assert_eq!(fs::read_to_string(&record).unwrap(), prior);

    fs::remove_file(root.join("timer")).unwrap();
    fs::write(root.join("fail"), "").unwrap();
    let failed = run(&["run"], false);
    assert_eq!(failed["priority"], warm["priority"]);
    assert_eq!(failed["steps"][1]["previous_wait"], true);
    assert!(root.join("timer").is_file());
    assert_eq!(fs::read_to_string(&record).unwrap(), prior);

    let mut other = manifest;
    other["steps"][1]["argv"] = json!(["touch", "changed"]);
    ci::write(&root, other);
    let changed = run(&["plan"], true);
    assert_eq!(changed["priority"], plain["priority"]);
    assert_ne!(changed["steps"][1]["previous_wait"], true);
}

#[test]
fn learned_pool_is_opt_in_fresh_bypasses_and_failure_retires_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let cache = dir.path().join("private");
    let mut recipe = json!({"version":1,"steps":[{
        "id":"waits","argv":["sh","-ec","echo run >> calls; test ! -f fail"],
        "memory_mib":64,"worker_pool":{"env":"TRIAL_WORKERS","max":4,"worker_mib":32,
        "worker_tasks":4,"adaptive":true}
    }]});
    ci::write(&root, recipe.clone());
    let run = |args: &[&str], ok| ci::with_cache(&root, &cache, args, ok);
    let initial = run(&["plan"], true);
    let mut sha = Sha256::new();
    sha.update(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    sha.update(initial["manifest_sha256"].as_str().unwrap().as_bytes());
    let key = format!("{:x}", sha.finalize());
    let folder = directory(&cache);
    let record = folder.join(&key[..2]);
    let learn = || {
        fs::write(
            &record,
            json!({"key":key,"costs_ms":[5000],"waits":[0]}).to_string(),
        )
        .unwrap()
    };
    learn();
    let preview = run(&["plan"], true);
    assert_eq!(preview["steps"][0]["previous_wait"], true);
    assert!(!root.join("calls").exists());
    let fresh = run(&["run", "--fresh"], true);
    assert!(fresh["steps"][0]["previous_wait"].is_null());
    let warm = run(&["run"], true);
    assert_eq!(warm["steps"][0]["previous_wait"], true);
    // The tiny command supplies no new evidence for a wait.
    assert_eq!(run(&["plan"], true)["steps"][0]["previous_wait"], false);
    learn();
    fs::write(root.join("fail"), "").unwrap();
    let failed = run(&["run"], false);
    assert_eq!(failed["steps"][0]["previous_wait"], true);
    assert_eq!(run(&["plan"], true)["steps"][0]["previous_wait"], false);
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "run\nrun\nrun\n"
    );
    learn();
    recipe["steps"][0]["worker_pool"]["adaptive"] = json!(false);
    ci::write(&root, recipe);
    assert_eq!(run(&["plan"], true)["steps"][0]["previous_wait"], false);
}

#[test]
fn feedback_respects_fresh_runs_caps_and_malformed_records() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let cache = dir.path().join("private");
    ci::write(
        &root,
        json!({"version":1,"steps":[{
            "id":"work","argv":["sh","-ec","echo \"$PILOT_WORKERS\" >> calls; test ! -f fail"],
            "memory_mib":56,"worker_pool":{"env":"PILOT_WORKERS","max":3,"worker_mib":24,
                "worker_tasks":4,"adaptive":true}
        }]}),
    );
    let run = |args: &[&str], ok| ci::with_cache(&root, &cache, args, ok);
    let initial = run(&["plan"], true);
    let mut sha = Sha256::new();
    sha.update(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    sha.update(initial["manifest_sha256"].as_str().unwrap().as_bytes());
    let key = format!("{:x}", sha.finalize());
    let folder = directory(&cache);
    let record = folder.join(&key[..2]);
    let sample = json!({"anchor":{"workers":2,"ms":6200,"cpu_us":800000,"reported":null},
        "rate":"Quarter","hold":0});
    let save = |v: serde_json::Value| {
        fs::write(
            &record,
            json!({"key":key,"costs_ms":[6200],"pools":v}).to_string(),
        )
        .unwrap()
    };
    let preview = || run(&["plan"], true)["steps"][0]["learned_worker_millicores"].clone();
    for invalid in [json!([[0, sample], [0, sample]]), json!([[1, sample]])] {
        save(invalid);
        assert!(preview().is_null());
    }
    let mut invalid = sample.clone();
    invalid["anchor"]["workers"] = json!(65);
    save(json!([[0, invalid]]));
    assert!(preview().is_null());
    // A forged second increase must also meet the tighter CPU bound.
    invalid = sample.clone();
    invalid["anchor"]["cpu_us"] = json!(1_240_001);
    save(json!([[0, invalid]]));
    assert!(preview().is_null());
    // Neither the stored split nor the older waits-only fallback can
    // authorize wider launches after a quota change.
    let other = if initial["budget"]["cpu_millicores"] == 500
        || initial["budget"]["cpu_millicores"] == 501
    {
        375
    } else {
        250
    };
    let stale = json!({"anchor":{"workers":1,"ms":6200,"cpu_us":770000,"reported":null,
        "pair_millicores":other},"rate":"Half","hold":0});
    fs::write(
        &record,
        json!({"key":key,"costs_ms":[6200],"waits":[0],"pools":[[0,stale]]}).to_string(),
    )
    .unwrap();
    assert!(preview().is_null());
    let mut limited = sample.clone();
    limited["rate"] = json!("Half");
    limited["anchor"]["workers"] = json!(1);
    limited["anchor"]["reported"] = json!(32);
    for cap in [0, 1, 65] {
        limited["ceiling"] = json!(cap);
        save(json!([[0, limited]]));
        assert!(preview().is_null());
    }
    limited["ceiling"] = json!(2);
    save(json!([[0, limited]]));
    let bounded = run(&["plan"], true);
    assert_eq!(bounded["steps"][0]["worker_pool"]["retained_max"], 2);
    assert!(bounded["thread_plan"]["work"].as_u64().unwrap() <= 2);
    save(json!([[0, sample]]));
    let expected = if initial["budget"]["cpu_millicores"].as_u64().unwrap() < 1000 {
        assert!(preview().is_null());
        save(json!([[0, limited]]));
        500
    } else {
        250
    };
    for mode in [0o755, 0o500] {
        fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        assert!(preview().is_null());
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(preview(), expected);
    assert!(!root.join("calls").exists());
    let fresh = run(&["run", "--fresh"], true);
    assert!(fresh["steps"][0]["worker_pool"]["learned_worker_millicores"].is_null());
    assert_eq!(preview(), expected);
    fs::write(root.join("fail"), "").unwrap();
    let failed = run(&["run"], false);
    assert_eq!(
        failed["steps"][0]["worker_pool"]["learned_worker_millicores"],
        expected
    );
    assert!(preview().is_null());
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(calls.lines().all(|n| matches!(n, "1" | "2" | "3")));
}
