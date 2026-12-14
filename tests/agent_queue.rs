mod support;

use agent_os::jobs::Store;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use support::git;

fn workstation(bin: &str, home: &Path, project: &str) -> Command {
    let mut command = Command::new(bin);
    command
        .current_dir(home.join("Projects").join(project))
        .env("HOME", home)
        .env("AOS_CONFIG", home)
        .env("AOS_DATA", home)
        .env("AOS_RUNTIME", home);
    command
}

fn invoke(home: &Path, project: &str, args: &[&str], success: bool) -> Value {
    let output = workstation(env!("CARGO_BIN_EXE_aos"), home, project)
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

#[tokio::test]
async fn first_submission_on_a_fresh_worker_gets_a_durable_timed_result() {
    use std::time::Duration;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let root = home.join("Projects/example");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("file.rs"), "fn main() {}").unwrap();
    let cmd = workstation(env!("CARGO_BIN_EXE_aos-worker"), home, "example");
    let mut worker = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !home.join("wakeup.sock").exists() {
            assert!(worker.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("worker readiness");
    let cli = |args: &[&str]| invoke(home, "example", args, true);
    let job = cli(&["check", "map"]);
    let id = job["id"].as_str().unwrap();
    let done = cli(&["wait", id, "5"]);
    worker.kill().await.unwrap();
    assert_eq!(done["state"], "passed");
    assert!(done["elapsed_ms"].is_u64());
    let (_, output) = done["output"].as_str().unwrap().split_once('\n').unwrap();
    assert_eq!(serde_json::from_str::<Value>(output).unwrap()["files"], 1);
    assert_eq!(cli(&["job", id]), done);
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

#[test]
fn mode_selector_guards_job_and_desktop_admission_even_if_services_are_invoked_directly() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let root = home.join("Projects/example");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    drop(Store::open(&home.join("jobs.db")).unwrap());
    let run = |args: &[&str], ok| invoke(home, "example", args, ok);
    assert_eq!(run(&["mode"], true)["mode"], "both");
    let link = home.join("mode");
    fs::create_dir_all(home.join("modes/ci")).unwrap();
    fs::write(home.join("modes/ci/ci"), "").unwrap();
    fs::create_dir_all(home.join("modes/agents")).unwrap();
    fs::write(home.join("modes/agents/agents"), "").unwrap();
    symlink("modes/agents", &link).unwrap();
    run(&["check", "map"], false);
    assert_eq!(run(&["mode"], true)["mode"], "agents");
    fs::remove_file(&link).unwrap();
    symlink("modes/ci", &link).unwrap();
    run(&["desktop", "start"], false);
    run(&["mcp"], false);
    assert!(!home.join("desktop.requested").exists());
    let switching = fs::File::open(home.join("modes")).unwrap();
    switching.lock().unwrap();
    run(&["check", "map"], false);
    drop(switching);
    assert_eq!(run(&["check", "map"], true)["state"], "queued");
    assert_eq!(run(&["activity"], true)["jobs"], 1);
    fs::remove_file(home.join("modes/ci/ci")).unwrap();
    assert_eq!(run(&["mode"], true)["mode"], "unknown");
    run(&["activity"], false);
    run(&["check", "map"], false);
}
