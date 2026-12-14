use agent_os::jobs::{Report, Store, Submit, Task};
use tempfile::tempdir;
use uuid::Uuid;

fn request() -> Submit {
    Submit {
        id: Uuid::new_v4().to_string(),
        project: "engine".into(),
        task: Task::TestRust,
        expected_sha256: None,
    }
}

#[test]
fn crash_recovery_preserves_backlog_and_does_not_repeat_an_uncertain_action() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("jobs.db");
    let mut first = request();
    let next = request();
    {
        let mut q = Store::open(&db).unwrap();
        q.submit(&first).unwrap();
        q.submit(&first).unwrap();
        q.submit(&next).unwrap();
        assert_eq!(q.recent().unwrap().len(), 2);
        assert_eq!(q.claim(true).unwrap().unwrap().id, first.id);
        assert!(q.claim(true).unwrap().is_none());
    }
    let mut q = Store::open(&db).unwrap();
    assert_eq!(q.recover().unwrap(), 1);
    assert_eq!(q.submit(&first).unwrap().state, "interrupted");
    first.project = "different".into();
    assert!(q.submit(&first).is_err());
    assert!(
        q.finish(&first.id, &Report::new(true, "stale worker"))
            .is_err()
    );
    assert_eq!(q.claim(true).unwrap().unwrap().id, next.id);
}

#[test]
fn small_worker_can_admit_interpreter_tests_without_admitting_a_compiler() {
    use agent_os::system::Metrics;
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jobs.db")).unwrap();
    let compiler = Submit {
        task: Task::TestRust,
        ..request()
    };
    let script = Submit {
        task: Task::TestPython,
        ..request()
    };
    store.submit(&compiler).unwrap();
    store.submit(&script).unwrap();
    let mut limits = Metrics {
        mem_free: 2 << 30,
        disk_free: 2 << 30,
        host_free: 4 << 30,
        build_memory: Some(380 << 20),
        build_tasks: Some(10),
        ..Metrics::default()
    };
    assert!(store.claim_eligible(&limits).unwrap().is_none());
    limits.build_tasks = Some(64);
    assert_eq!(
        store.claim_eligible(&limits).unwrap().unwrap().id,
        script.id
    );
    store
        .finish(&script.id, &Report::new(true, "passed"))
        .unwrap();
    assert!(store.claim_eligible(&limits).unwrap().is_none());
    limits.build_memory = Some(900 << 20);
    assert_eq!(
        store.claim_eligible(&limits).unwrap().unwrap().id,
        compiler.id
    );
}

#[test]
fn under_pressure_small_tasks_advance_and_cancellation_wins_completion_races() {
    let dir = tempdir().unwrap();
    let mut q = Store::open(&dir.path().join("q.db")).unwrap();
    let large = request();
    let small = Submit {
        task: Task::CheckDiff,
        ..request()
    };
    q.submit(&large).unwrap();
    q.submit(&small).unwrap();
    assert_eq!(q.claim(false).unwrap().unwrap().id, small.id);
    assert!(q.cancel(&small.id).unwrap());
    assert!(q.stopping(&small.id).unwrap());
    q.finish(&small.id, &Report::new(true, "just finished"))
        .unwrap();
    assert_eq!(q.get(&small.id).unwrap().unwrap().state, "cancelled");
    assert!(q.claim(false).unwrap().is_none());
    assert!(q.cancel(&large.id).unwrap());
    assert!(!q.cancel(&large.id).unwrap());
    assert!(q.claim(true).unwrap().is_none());
}

#[test]
fn an_old_blocked_job_stays_visible_as_light_work_and_log_retention_advance() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("jobs.db");
    let mut store = Store::open(&db).unwrap();
    let blocked = request();
    store.submit(&blocked).unwrap();
    // Import a long history at once, including a task from a future release.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<225)
        INSERT INTO jobs(id,project,task,ended,state,output) SELECT 'old-'||i,'engine',
        CASE WHEN i=225 THEN 'future_check' ELSE 'map' END,unixepoch(),'passed','output' FROM n",
    )
    .unwrap();
    store.compact().unwrap();
    assert_eq!(store.recent().unwrap()[0].id, blocked.id);
    let recent = store.project_jobs("engine").unwrap();
    assert_eq!(recent.len(), 40);
    assert_eq!(recent[0].id, blocked.id);
    assert_eq!(recent[1].task, Task::Unsupported);
    assert!(store.get("old-25").unwrap().unwrap().output.is_none());
    assert_eq!(
        store.get("old-26").unwrap().unwrap().output.as_deref(),
        Some("output")
    );
    assert!(store.cancel(&blocked.id).unwrap());
    assert!(store.claim(true).unwrap().is_none());
}

#[test]
fn upgrading_history_preserves_evidence_and_never_invents_precise_timings() {
    let tmp = tempdir().unwrap();
    let db = tmp.path().join("jobs.db");
    let req = request();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE jobs(id TEXT UNIQUE, project TEXT, task TEXT, state TEXT,
         created INTEGER, started INTEGER, ended INTEGER, output TEXT) STRICT;
         CREATE TABLE job_steps(job_id TEXT PRIMARY KEY, steps TEXT NOT NULL) STRICT, WITHOUT ROWID;
         INSERT INTO jobs VALUES ('ci-old', 'engine', 'ci', 'passed', 1, 2, 4, 'built');
         INSERT INTO job_steps VALUES ('ci-old', '[{\"id\":\"compile\",\"state\":\"passed\"}]');",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO jobs VALUES (?, 'engine', 'test_rust', 'passed', 1, 2, 2, 'old log')",
        [&req.id],
    )
    .unwrap();
    drop(conn);
    for _ in 0..2 {
        let mut store = Store::open(&db).unwrap();
        let original = store.submit(&req).unwrap();
        assert_eq!(original.state, "passed");
        assert_eq!(original.output.as_deref(), Some("old log"));
        assert_eq!(original.elapsed_ms, None);
        let ci = store.get("ci-old").unwrap().unwrap();
        assert_eq!(ci.pipeline.unwrap()[0]["id"], "compile");
        assert_eq!(ci.usage, None);
        assert!(store.claim(true).unwrap().is_none());
    }
}

#[tokio::test]
async fn failed_schema_upgrade_leaves_no_partial_tables_or_false_ready_socket() {
    use agent_os::{jobs::run_worker, system::Paths};
    let temp = tempdir().unwrap();
    let dir = temp.path().to_owned();
    let paths = Paths {
        home: dir.clone(),
        projects: dir.clone(),
        config: dir.clone(),
        run: dir.clone(),
        data: dir.clone(),
    };
    let conn = rusqlite::Connection::open(paths.database()).unwrap();
    // Simulate older, incompatible storage. The new index on task will fail
    // partway through schema installation. Preserve the existing history.
    conn.execute_batch(
        "CREATE TABLE jobs(id TEXT UNIQUE, project TEXT, state TEXT, ended INTEGER, output TEXT);
        INSERT INTO jobs VALUES ('original', 'app', 'passed', 1, 'log');",
    )
    .unwrap();
    let result = run_worker(paths).await.unwrap_err();
    assert!(result.to_string().contains("task"), "{result}");
    assert!(!dir.join("wakeup.sock").exists());
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type='table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
    let output: String = conn
        .query_row("SELECT output FROM jobs WHERE id='original'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(output, "log");
}
