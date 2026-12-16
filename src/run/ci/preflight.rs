//! Read-only queue preflight. No scope selection, history, executable
//! discovery or simulated waves are needed for a full, guarded submission.
use super::{Budget, Git, Pipeline, files, manifest, verified_manifest};
use crate::run::{Plan, Pool};
use serde_json::{Value, json};
use std::path::Path;

fn blocked(
    plan: &Plan,
    current: Budget,
    ceiling: impl FnOnce() -> Budget,
    worker: bool,
) -> Option<&'static str> {
    let fits = |b: Budget| (!worker || b.worker_room()) && Pool::new(plan, b).is_ok();
    if fits(current) {
        None
    } else if fits(ceiling()) {
        Some("busy")
    } else {
        Some("exceeds_limits")
    }
}

// A free worker still needs enough room for the specific graph.
// The execution path still checks the manifest, Git inputs and current
// capacity. Invalid or impossible requests must reach it for diagnostics.
pub(crate) fn waiting_for_capacity(root: &Path, m: &crate::system::Metrics) -> bool {
    Pipeline::load(root, true).is_ok_and(|pipeline| {
        blocked(
            &pipeline.plan,
            Budget::queued(m),
            || Budget::ci_ceiling(false),
            true,
        ) == Some("busy")
    })
}

pub(crate) fn preflight(root: &Path, worker: bool) -> Value {
    let target = if worker { "queue" } else { "terminal" };
    let reject = |reason: &str| json!({"target":target,"preflight":reason});
    let Ok(pipeline) = Pipeline::load(root, worker) else {
        return reject("invalid_manifest");
    };
    let current = if worker {
        Budget::worker()
    } else {
        Budget::ci()
    };
    if let Some(reason) = blocked(
        &pipeline.plan,
        current,
        || Budget::ci_ceiling(worker),
        worker,
    ) {
        return reject(reason);
    }
    match verified_manifest(root) {
        Ok(true) => {}
        Ok(false) => return reject("manifest_excluded"),
        Err(_) => return reject("git_unavailable"),
    }
    let Ok(source) = Git.fingerprint(root) else {
        return reject("git_unavailable");
    };
    if source.sha256.is_none() {
        return reject("unverified_inputs");
    }
    // Fail closed on edits during the read. The worker independently
    // verifies the checkout and live capacity again before running it.
    if !manifest::read(root).is_ok_and(|s| files::digest(&s) == pipeline.hash) {
        return reject("manifest_changed");
    }
    json!({"target":target,"preflight":"ready","manifest_sha256":pipeline.hash,"source":source})
}

#[test]
fn an_unestimated_command_reserves_memory_in_the_queue_even_when_running_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".aos")).unwrap();
    std::fs::write(
        root.join(".aos/ci.json"),
        r#"{"version":1,"steps":[{"id":"check","argv":["true"]}]}"#,
    )
    .unwrap();
    let small = Budget {
        command_memory_mib: Some(88),
        task_slots: Some(20),
        ..Budget::local()
    };
    let local = Pipeline::load(root, false).unwrap();
    let queued = Pipeline::load(root, true).unwrap();
    assert!(Pool::new(&local.plan, small).is_ok());
    assert!(Pool::new(&queued.plan, small).is_err());
    let larger = Budget {
        command_memory_mib: Some(128),
        ..small
    };
    assert!(Pool::new(&queued.plan, larger).is_ok());
    assert_eq!(local.hash, queued.hash);
}

#[test]
fn only_temporary_capacity_shortages_support_a_retry() {
    let plan: Plan = serde_json::from_value(json!({"steps":[
        {"id":"test","argv":["true"],"memory_mib":256}
    ]}))
    .unwrap();
    let budget = |memory, tasks| Budget {
        command_memory_mib: Some(memory),
        task_slots: Some(tasks),
        ..Budget::local()
    };
    assert_eq!(
        blocked(&plan, budget(256, 1), || unreachable!(), false),
        None
    );
    for now in [budget(255, 1), budget(256, 0)] {
        assert_eq!(blocked(&plan, now, || budget(256, 1), false), Some("busy"));
        assert_eq!(
            blocked(&plan, now, || budget(255, 8), false),
            Some("exceeds_limits")
        );
    }
}
