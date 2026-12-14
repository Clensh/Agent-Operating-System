mod support;

use agent_os::jobs::Store;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use support::git;

fn invoke(home: &Path, project: &str, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(home.join("Projects").join(project))
        .env("HOME", home)
        .env("AOS_CONFIG", home)
        .env("AOS_DATA", home)
        .env("AOS_RUNTIME", home)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if success {
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        Value::Null
    }
}

#[test]
fn cli_retries_are_bound_to_the_project_task_and_requested_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let db = Store::open(&home.join("jobs.db")).unwrap();
    for name in ["one", "two"] {
        let project = home.join("Projects").join(name);
        fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q"]);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let hash = "a".repeat(64);
    let submit = ["check", "npm", "--id", &id, "--expect", &hash];
    for _ in 0..2 {
        let job = invoke(home, "one", &submit, true);
        assert_eq!(job["expected_sha256"], hash);
        assert_eq!(job["id"], id);
    }
    invoke(home, "one", &["check", "npm", "--id", &id], false);
    invoke(
        home,
        "one",
        &["check", "rust", "--id", &id, "--expect", &hash],
        false,
    );
    invoke(home, "one", &["check", "map", "--expect", &hash], false);
    invoke(home, "one", &["check", "npm", "--expect", "partial"], false);
    invoke(
        home,
        "one",
        &["check", "rust", "--id", &id, "--id", &id],
        false,
    );
    invoke(home, "two", &submit, false);
    invoke(home, "two", &["cancel", &id], false);
    invoke(home, "two", &["job", &id], false);
    assert_eq!(invoke(home, "two", &["jobs"], true), serde_json::json!([]));
    fs::write(home.join("drain"), b"1").unwrap();
    invoke(home, "one", &["check", "diff"], false);
    assert_eq!(db.recent().unwrap().len(), 1);
    invoke(home, "one", &["cancel", &id], true);
    assert_eq!(
        invoke(home, "one", &["job", &id], true)["state"],
        "cancelled"
    );
    invoke(home, "one", &["wait", &id], false);
}

#[tokio::test]
async fn stale_requests_never_launch_and_only_stable_successes_record_evidence() {
    use agent_os::{
        jobs::{Submit, Task, execute},
        project::Git,
        system::{Metrics, Paths},
    };
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let paths = Paths {
        data: home.clone(),
        projects: home.join("Projects"),
        config: home.clone(),
        run: home.clone(),
        home,
    };
    let root = paths.projects.join("parser");
    fs::create_dir_all(root.join("tests")).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), "invoked\n").unwrap();
    let source = root.join("tests/test_parser.py");
    fs::write(&source,"import unittest\nfrom pathlib import Path\nclass Test(unittest.TestCase):\n    def test_run(self):\n        Path('invoked').touch()\n").unwrap();
    let hash = || Git.fingerprint(&root).unwrap().sha256.unwrap();
    let mut store = Store::open(&paths.database()).unwrap();
    let submit = |db: &mut Store| {
        let req = Submit {
            id: uuid::Uuid::new_v4().to_string(),
            project: "parser".into(),
            task: Task::TestPython,
            expected_sha256: Some(hash()),
        };
        db.enqueue(&paths, &req).unwrap();
        assert!(db.claim(false).unwrap().is_none());
        let job = db.claim(true).unwrap().unwrap();
        assert_eq!(job.expected_sha256, req.expected_sha256);
        job
    };
    let metrics = Metrics::default();
    let stale = submit(&mut store);
    fs::write(root.join("work.py"), "v=2").unwrap();
    let err = execute(&stale, &paths, &store, &metrics).await.unwrap_err();
    assert!(err.to_string().contains("did not start") && !root.join("invoked").exists());
    store.recover().unwrap();
    let good = submit(&mut store);
    let result = execute(&good, &paths, &store, &metrics).await.unwrap();
    assert!(
        result.ok && root.join("invoked").exists(),
        "{}",
        result.output
    );
    store.finish(&good.id, &result).unwrap();
    let saved = store.get(&good.id).unwrap().unwrap();
    assert_eq!(saved.verified_sha256, Some(hash()));
    assert_eq!(saved.state, "passed");
    let evidence = || invoke(&paths.home, "parser", &["evidence"], true);
    let status = evidence();
    assert_eq!(status["tests"][0]["matches_current"], true);
    assert!(status["tests"][0].get("output").is_none());
    fs::write(root.join("work.py"), "v=4").unwrap();
    assert_eq!(evidence()["tests"][0]["matches_current"], false);
    fs::write(root.join(".env"), "").unwrap();
    assert!(evidence()["tests"][0]["matches_current"].is_null());
    fs::remove_file(root.join(".env")).unwrap();
    let cancelled = submit(&mut store);
    store.cancel(&cancelled.id).unwrap();
    store.finish(&cancelled.id, &result).unwrap();
    assert!(
        store
            .get(&cancelled.id)
            .unwrap()
            .unwrap()
            .verified_sha256
            .is_none()
    );

    let code = fs::read_to_string(&source).unwrap();
    fs::write(
        &source,
        code + "        Path('work.py').write_text('v=3')\n",
    )
    .unwrap();
    let changed = submit(&mut store);
    let drift = execute(&changed, &paths, &store, &metrics).await.unwrap();
    assert!(
        !drift.ok && drift.output.contains("changed during testing"),
        "{}",
        drift.output
    );
    store.finish(&changed.id, &drift).unwrap();
    assert!(
        store
            .get(&changed.id)
            .unwrap()
            .unwrap()
            .verified_sha256
            .is_none()
    );
}
