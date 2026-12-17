use super::claim;
use crate::{
    jobs::{Report, Store, Submit, Task},
    system::Metrics,
};

#[test]
fn repeated_console_reads_see_commits_and_release_the_wal_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.db");
    let mut worker = Store::open(&path).unwrap();
    let viewer = Store::open_readonly(&path).unwrap();
    let mut revision = viewer.revision().unwrap();
    for task in [Task::TestRust, Task::TestGo, Task::CheckDiff] {
        let request = Submit {
            id: uuid::Uuid::new_v4().to_string(),
            task,
            project: "engine".into(),
            expected_sha256: task.is_test().then(|| "b".repeat(64)),
        };
        assert!(viewer.get(&request.id).unwrap().is_none());
        let job = worker.submit(&request).unwrap();
        assert_ne!(revision, viewer.revision().unwrap());
        assert_eq!(viewer.recent().unwrap()[0].id, job.id);
        assert_eq!(worker.claim(true).unwrap().unwrap().id, job.id);
        let running = viewer.get(&job.id).unwrap().unwrap();
        assert_eq!(running.task, task);
        assert_eq!(running.expected_sha256, request.expected_sha256);
        assert_eq!(running.state, "running");
        revision = viewer.revision().unwrap();
        worker.finish(&job.id, &Report::new(true, "ok")).unwrap();
        assert_ne!(revision, viewer.revision().unwrap());
        assert_eq!(viewer.get(&job.id).unwrap().unwrap().state, "passed");
        assert_eq!(worker.submit(&request).unwrap().state, "passed");
        revision = viewer.revision().unwrap();
    }
    let busy: i32 = worker
        .conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0);
}

#[test]
fn shared_worker_spreads_slots_across_projects_and_makes_room_for_the_next_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jobs.db")).unwrap();
    let m = Metrics {
        cores: 8,
        disk_free: 8 << 30,
        host_free: 8 << 30,
        mem_free: 12 << 30,
        ..Default::default()
    };
    let mut ids = Vec::new();
    for (name, task) in [
        ("backend", Task::TestRust),
        ("backend", Task::Map),
        ("client", Task::TestGo),
        ("runner", Task::Ci),
        ("later", Task::CheckDiff),
    ] {
        let req = Submit {
            id: uuid::Uuid::new_v4().to_string(),
            project: name.into(),
            task,
            expected_sha256: (task == Task::Ci).then(|| "a".repeat(64)),
        };
        ids.push(store.submit(&req).unwrap().id);
    }
    let first = claim(&mut store, &m, 0, 8, dir.path()).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!((&first[0].0.id, first[0].1), (&ids[0], 4));
    assert_eq!((&first[1].0.id, first[1].1), (&ids[2], 4));
    let end =
        |s: &mut Store, index: usize| s.finish(&ids[index], &Report::new(true, "ok")).unwrap();
    end(&mut store, 2);
    assert!(claim(&mut store, &m, 1, 4, dir.path()).unwrap().is_empty());
    end(&mut store, 0);
    let next = claim(&mut store, &m, 0, 8, dir.path()).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].0.id, ids[1]);
    end(&mut store, 1);
    let ci = claim(&mut store, &m, 0, 8, dir.path()).unwrap();
    assert_eq!(ci.len(), 1);
    assert_eq!((&ci[0].0.id, ci[0].1), (&ids[3], 8));
    assert!(claim(&mut store, &m, 1, 7, dir.path()).unwrap().is_empty());
    end(&mut store, 3);
    assert_eq!(
        claim(&mut store, &m, 0, 8, dir.path()).unwrap()[0].0.id,
        ids[4]
    );
}

#[test]
fn the_small_worker_can_run_a_planned_pipeline_but_keeps_builds_and_waits_exclusive() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jobs.db")).unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join(".aos")).unwrap();
    std::fs::write(
        root.join(".aos/ci.json"),
        r#"{"version":1,"steps":[{"id":"parse","argv":["true"],"memory_mib":16}]}"#,
    )
    .unwrap();
    let mut ids = Vec::new();
    for task in [Task::TestRust, Task::Ci, Task::TestPython] {
        let req = Submit {
            id: uuid::Uuid::new_v4().to_string(),
            project: "repo".into(),
            task,
            expected_sha256: (task == Task::Ci).then(|| "c".repeat(64)),
        };
        ids.push(store.submit(&req).unwrap().id);
    }
    let mut m = Metrics {
        cores: 2,
        disk_free: 2 << 30,
        host_free: 4 << 30,
        mem_free: 2 << 30,
        build_memory: Some(64 << 20),
        build_tasks: Some(11),
        ..Metrics::default()
    };
    let take = |q: &mut Store, m: &Metrics| claim(q, m, 0, 1, dir.path()).unwrap();
    assert!(take(&mut store, &m).is_empty());
    m.build_tasks = Some(16);
    for limited in [
        Metrics {
            mem_free: 600 << 20,
            ..m
        },
        Metrics {
            build_memory: Some(63 << 20),
            ..m
        },
        Metrics {
            io_pressure: 18.,
            ..m
        },
        Metrics {
            host_free: 1800 << 20,
            ..m
        },
    ] {
        assert!(take(&mut store, &limited).is_empty());
    }
    let first = take(&mut store, &m);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0.id, ids[1]);
    assert!(take(&mut store, &m).is_empty());
    store.finish(&ids[1], &Report::new(true, "ok")).unwrap();
    assert!(take(&mut store, &m).is_empty());
    m.build_memory = Some(320 << 20);
    assert_eq!(take(&mut store, &m)[0].0.id, ids[2]);
    store.finish(&ids[2], &Report::new(true, "ok")).unwrap();
    assert!(take(&mut store, &m).is_empty());
    m.build_memory = Some(750 << 20);
    assert_eq!(take(&mut store, &m)[0].0.id, ids[0]);
}

#[test]
fn a_cancelled_pipeline_cannot_transfer_its_admission_to_another_job() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jobs.db")).unwrap();
    let submit = |q: &mut Store, project: &str| {
        q.submit(&Submit {
            id: uuid::Uuid::new_v4().to_string(),
            project: project.into(),
            task: Task::Ci,
            expected_sha256: Some("d".repeat(64)),
        })
        .unwrap()
        .id
    };
    let first = submit(&mut store, "first");
    let (observed, _, _) = store.queued_pipeline().unwrap().unwrap();
    assert_eq!(observed, first);
    let next = submit(&mut store, "next");
    assert!(store.cancel(&first).unwrap());
    // A normal build would fit at this point. Only the inspected ID may
    // use that observation, even if a different graph is now first.
    let m = Metrics {
        cores: 2,
        disk_free: 8 << 30,
        host_free: 8 << 30,
        mem_free: 4 << 30,
        build_memory: Some(1024 << 20),
        build_tasks: Some(16),
        ..Metrics::default()
    };
    assert!(
        store
            .claim_for_worker(&m, 2, Some(&observed))
            .unwrap()
            .is_none()
    );
    assert!(store.claim_for_worker(&m, 2, None).unwrap().is_none());
    assert_eq!(store.queued_pipeline().unwrap().unwrap().0, next);
    assert_eq!(
        store
            .claim_for_worker(&m, 2, Some(&next))
            .unwrap()
            .unwrap()
            .id,
        next
    );
}

#[test]
fn a_reservation_on_the_edge_of_the_limit_cannot_block_the_queue_forever() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jobs.db")).unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join(".aos")).unwrap();
    std::fs::write(
        root.join(".aos/ci.json"),
        r#"{"version":1,"steps":[{"id":"check","argv":["true"],"memory_mib":90}]}"#,
    )
    .unwrap();
    let id = store
        .submit(&Submit {
            id: uuid::Uuid::new_v4().to_string(),
            project: "repo".into(),
            task: Task::Ci,
            expected_sha256: Some("e".repeat(64)),
        })
        .unwrap()
        .id;
    let m = Metrics {
        cores: 2,
        disk_free: 2 << 30,
        host_free: 4 << 30,
        mem_free: 2 << 30,
        build_memory: Some(100 << 20),
        build_tasks: Some(16),
        ..Metrics::default()
    };
    assert!(claim(&mut store, &m, 0, 1, dir.path()).unwrap().is_empty());
    store
        .conn
        .execute("UPDATE jobs SET created=unixepoch()-45", [])
        .unwrap();
    // General worker safety holds still take precedence over age.
    let low = Metrics {
        build_tasks: Some(5),
        ..m
    };
    assert!(
        claim(&mut store, &low, 0, 1, dir.path())
            .unwrap()
            .is_empty()
    );
    // After the grace period the scheduler can report the actual shortfall.
    assert_eq!(claim(&mut store, &m, 0, 1, dir.path()).unwrap()[0].0.id, id);
}
