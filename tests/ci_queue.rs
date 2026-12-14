mod support;
use agent_os::{
    jobs::{Store, Submit, Task, evidence, execute},
    project::Git,
    system::{Metrics, Paths},
};
use serde_json::json;
use std::{fs, time::Duration};
use support::git;

fn paths(home: &std::path::Path) -> Paths {
    Paths {
        home: home.into(),
        projects: home.join("Projects"),
        run: home.into(),
        data: home.into(),
        config: home.into(),
    }
}

#[tokio::test]
async fn queue_rechecks_before_and_after_then_publishes_only_full_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp.path().canonicalize().unwrap());
    let root = paths.projects.join("demo");
    fs::create_dir_all(root.join(".aos")).unwrap();
    git(&root, &["init", "-q"]);
    let mut store = Store::open(&paths.database()).unwrap();
    let submit = |store: &mut Store, script: &str| {
        let config = json!({"version":1,"steps":[{"id":"check","argv":["sh","-c",script]}]});
        fs::write(root.join(".aos/ci.json"), config.to_string()).unwrap();
        let request = Submit {
            id: uuid::Uuid::new_v4().to_string(),
            task: Task::Ci,
            project: "demo".into(),
            expected_sha256: Git.fingerprint(&root).unwrap().sha256,
        };
        store.enqueue(&paths, &request).unwrap();
        store.claim(true).unwrap().unwrap()
    };
    let m = Metrics::default();
    let pass = submit(&mut store, "echo success");
    let report = execute(&pass, &paths, &store, &m).await.unwrap();
    assert!(
        report.ok && report.output.contains("passed  check") && report.output.contains("success")
    );
    store.finish(&pass.id, &report).unwrap();
    let steps = store.get(&pass.id).unwrap().unwrap().pipeline.unwrap();
    assert_eq!(steps[0]["state"], "passed");
    assert_eq!(steps[0]["id"], "check");
    assert!(steps[0].get("stdout").is_none());
    let v = evidence(&paths, &root).unwrap();
    assert_eq!(v["tests"][0]["matches_current"], true);
    let changing = submit(&mut store, "echo change > extra");
    let report = execute(&changing, &paths, &store, &m).await.unwrap();
    assert!(!report.ok && report.output.contains("Git inputs changed"));
    store.finish(&changing.id, &report).unwrap();
    let late = submit(&mut store, "touch wrong");
    fs::write(root.join("extra"), "later").unwrap();
    assert!(execute(&late, &paths, &store, &m).await.is_err());
    assert!(!root.join("wrong").exists());
    store
        .finish(
            &late.id,
            &agent_os::jobs::Report::new(false, "input changed"),
        )
        .unwrap();
    let v = evidence(&paths, &root).unwrap();
    assert!(v["tests"][0]["verified_sha256"].is_null());
}

#[tokio::test]
async fn cancel_drops_the_active_process_group_and_blocked_followers() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp.path().canonicalize().unwrap());
    let root = paths.projects.join("demo");
    fs::create_dir_all(root.join(".aos")).unwrap();
    git(&root, &["init", "-q"]);
    let config = json!({"version":1,"steps":[
        {"id":"child","argv":["sh","-c","echo starting; echo diagnostic >&2; touch started; sleep 10"]},
        {"id":"dependent","after":["child"],"argv":["touch","wrong"]}]});
    fs::write(root.join(".aos/ci.json"), config.to_string()).unwrap();
    let mut store = Store::open(&paths.database()).unwrap();
    let request = Submit {
        id: uuid::Uuid::new_v4().to_string(),
        task: Task::Ci,
        project: "demo".into(),
        expected_sha256: Git.fingerprint(&root).unwrap().sha256,
    };
    store.enqueue(&paths, &request).unwrap();
    let job = store.claim(true).unwrap().unwrap();
    let kill = async {
        while !root.join("started").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let live = paths.run.join("pipeline.json");
        let log = paths.run.join("pipeline-log.json");
        // A slow child may have its two pipes drained on separate ticks.
        let (v, tail) = loop {
            if let (Ok(state), Ok(output)) = (fs::read(&live), fs::read(&log)) {
                let v: serde_json::Value = serde_json::from_slice(&state).unwrap();
                let tail: serde_json::Value = serde_json::from_slice(&output).unwrap();
                let text = tail["text"].as_str().unwrap();
                if v["log_revision"] == tail["revision"]
                    && text.contains("starting")
                    && text.contains("diagnostic")
                {
                    break (v, tail);
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(v["steps"][0]["state"], "running");
        assert!(v["steps"][0]["started"].is_u64());
        assert_eq!(v["steps"][0]["threads"], 1);
        assert_eq!(v["steps"][1]["state"], "pending");
        assert!(!v.to_string().contains("touch"));
        assert!(!v.to_string().contains("diagnostic"));
        assert_eq!(tail["id"], job.id);
        assert!(tail["revision"].as_u64().unwrap() > 0);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(log.metadata().unwrap().permissions().mode() & 0o077, 0);
        store.cancel(&job.id).unwrap();
    };
    let metrics = Metrics::default();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(execute(&job, &paths, &store, &metrics), kill)
    })
    .await
    .unwrap()
    .0
    .unwrap();
    assert!(!result.ok && !root.join("wrong").exists());
    assert!(!paths.run.join("pipeline.json").exists());
    assert!(!paths.run.join("pipeline-log.json").exists());
    store.finish(&job.id, &result).unwrap();
    assert_eq!(store.get(&job.id).unwrap().unwrap().state, "cancelled");
}
