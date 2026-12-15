//! Read-only queue preflight. No scope selection, history, executable
//! discovery or simulated waves are needed for a full, guarded submission.
use super::{Budget, Git, Pipeline, files, manifest, verified_manifest};
use crate::run::{Plan, Pool};
use serde_json::{Value, json};
use std::path::Path;

fn blocked(plan: &Plan, current: Budget, ceiling: impl FnOnce() -> Budget) -> Option<&'static str> {
    if Pool::new(plan, current).is_ok() {
        None
    } else if Pool::new(plan, ceiling()).is_ok() {
        Some("busy")
    } else {
        Some("exceeds_limits")
    }
}

pub(crate) fn preflight(root: &Path, worker: bool) -> Value {
    let target = if worker { "queue" } else { "terminal" };
    let reject = |reason: &str| json!({"target":target,"preflight":reason});
    let Ok(pipeline) = Pipeline::load(root) else {
        return reject("invalid_manifest");
    };
    let current = if worker {
        Budget::worker()
    } else {
        Budget::ci()
    };
    if let Some(reason) = blocked(&pipeline.plan, current, || Budget::ci_ceiling(worker)) {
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
    assert_eq!(blocked(&plan, budget(256, 1), || unreachable!()), None);
    for now in [budget(255, 1), budget(256, 0)] {
        assert_eq!(blocked(&plan, now, || budget(256, 1)), Some("busy"));
        assert_eq!(
            blocked(&plan, now, || budget(255, 8)),
            Some("exceeds_limits")
        );
    }
}
