use agent_os::jobs::{Store, Submit, Task};
use tempfile::tempdir;
use uuid::Uuid;

fn request() -> Submit {
    Submit {
        id: Uuid::new_v4().to_string(),
        project: "engine".into(),
        task: Task::TestRust,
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
    assert!(q.finish(&first.id, true, "stale worker").is_err());
    assert_eq!(q.claim(true).unwrap().unwrap().id, next.id);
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
    q.finish(&small.id, true, "just finished").unwrap();
    assert_eq!(q.get(&small.id).unwrap().unwrap().state, "cancelled");
    assert!(q.claim(false).unwrap().is_none());
    assert!(q.cancel(&large.id).unwrap());
    assert!(!q.cancel(&large.id).unwrap());
    assert!(q.claim(true).unwrap().is_none());
}
