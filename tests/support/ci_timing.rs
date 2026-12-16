use super::ci;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;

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
    let folder = cache.join("agent-os/ci-v1/timings");
    fs::create_dir_all(&folder).unwrap();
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
