use super::claim;
use crate::{
    jobs::{Report, Store, Submit, Task},
    system::Metrics,
};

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
    let first = claim(&mut store, &m, 0, 8).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!((&first[0].0.id, first[0].1), (&ids[0], 4));
    assert_eq!((&first[1].0.id, first[1].1), (&ids[2], 4));
    let end =
        |s: &mut Store, index: usize| s.finish(&ids[index], &Report::new(true, "ok")).unwrap();
    end(&mut store, 2);
    assert!(claim(&mut store, &m, 1, 4).unwrap().is_empty());
    end(&mut store, 0);
    let next = claim(&mut store, &m, 0, 8).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].0.id, ids[1]);
    end(&mut store, 1);
    let ci = claim(&mut store, &m, 0, 8).unwrap();
    assert_eq!(ci.len(), 1);
    assert_eq!((&ci[0].0.id, ci[0].1), (&ids[3], 8));
    assert!(claim(&mut store, &m, 1, 7).unwrap().is_empty());
    end(&mut store, 3);
    assert_eq!(claim(&mut store, &m, 0, 8).unwrap()[0].0.id, ids[4]);
}
