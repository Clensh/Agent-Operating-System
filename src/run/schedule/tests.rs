use super::Scheduler;
use crate::{
    run::{
        Plan,
        admission::{Allocation, Target, ThreadPlan},
    },
    system::Budget,
};
use serde_json::json;
use std::{cell::Cell, time::Duration};

fn two_slots() -> Budget {
    Budget {
        cpu_millicores: 2000,
        command_parallelism: 2,
        hinted_parallelism: 2,
        command_memory_mib: Some(160),
        task_slots: Some(2),
        ..Budget::local()
    }
}

#[tokio::test]
async fn a_suite_can_return_a_slot_without_finishing_or_releasing_its_lock() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":2,"steps":[
        {"id":"suite","argv":["suite"],"exclusive":"db","memory_mib":84},
        {"id":"locked","argv":["edit"],"exclusive":"db","memory_mib":30},
        {"id":"large","argv":["build"],"memory_mib":33},
        {"id":"peer","argv":["lint"],"memory_mib":32},
        {"id":"child","argv":["pack"],"after":["suite"],"memory_mib":16}
    ]}))
    .unwrap();
    let mut scheduler = Scheduler::new(
        &plan,
        vec![vec![], vec![], vec![], vec![], vec![0]],
        two_slots,
    )
    .unwrap();
    let mut targets = vec![Target::build(1); 5];
    targets[0] = Target::suite(2, 84, 64, false);
    scheduler.threads = ThreadPlan {
        early: Some((1, targets.clone())),
        targets,
    };

    let peer = tokio::sync::Notify::new();
    let returned = Cell::new(None);
    let finished = Cell::new(false);
    let step = |i, _, allocation: Allocation| {
        let (peer, returned, finished) = (&peer, &returned, &finished);
        async move {
            match i {
                0 => {
                    assert_eq!((allocation.threads, allocation.memory_mib), (2, 128));
                    returned.set(Some((0, 1)));
                    peer.notified().await;
                    finished.set(true);
                }
                3 => {
                    assert!(!finished.get());
                    peer.notify_one();
                }
                1 | 2 => assert!(finished.get()),
                _ => panic!("a failed dependency must block its child"),
            }
            Ok(json!({"ok": i != 0}))
        }
    };
    let run = scheduler.run_observed(None, step, |_, _| {}, || returned.take());
    let result = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .expect("independent peer was never admitted")
        .unwrap();
    let steps = &result["steps"];
    assert_eq!(steps[0]["threads"], 2);
    assert_eq!(steps[0]["reserved_mib"], 128);
    assert_eq!(steps[3]["ok"], true);
    for step in &steps.as_array().unwrap()[..4] {
        assert!(step["start_offset_us"].is_u64());
        assert!(step.get("overlap_cpu_percent").is_none());
    }
    assert!(steps[3]["start_offset_us"].as_u64() >= steps[0]["start_offset_us"].as_u64());
    assert!(steps[4].get("start_offset_us").is_none());
    assert_eq!(steps[4]["blocked_by"], "suite");
    assert_eq!(result["ok"], false);
}

#[tokio::test]
async fn independent_checks_overlap_without_taking_a_thread_from_the_next_build() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":2,"steps":[
        {"id":"suite","argv":["suite"],"exclusive":"build","memory_mib":84},
        {"id":"compile","argv":["compile"],"exclusive":"build","memory_mib":84},
        {"id":"short","argv":["lint"],"memory_mib":32},
        {"id":"other","argv":["format"],"memory_mib":32}
    ]}))
    .unwrap();
    let mut scheduler = Scheduler::new(&plan, vec![vec![]; 4], || Budget {
        command_memory_mib: Some(550),
        ..two_slots()
    })
    .unwrap();
    let targets = vec![
        Target::build(2),
        Target::build(2),
        Target::build(1),
        Target::build(1),
    ];
    scheduler.threads = ThreadPlan {
        early: Some((2, targets.clone())),
        targets,
    };
    let peer = tokio::sync::Notify::new();
    let returned = Cell::new(None);
    let finish_check = tokio::sync::Notify::new();
    let step = |i, _, allocation: Allocation| {
        let (peer, returned, finish_check) = (&peer, &returned, &finish_check);
        async move {
            match i {
                0 => {
                    assert_eq!(allocation.threads, 2);
                    returned.set(Some((0, 1)));
                    peer.notified().await;
                }
                1 => assert_eq!(allocation.threads, 2),
                2 => {
                    peer.notify_one();
                    finish_check.notified().await;
                }
                // The build lock is now free. Keep both short checks
                // together while the compiler waits for both threads.
                3 => finish_check.notify_one(),
                _ => unreachable!(),
            }
            Ok(json!({"ok":true}))
        }
    };
    let run = scheduler.run_observed(None, step, |_, _| {}, || returned.take());
    let result = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["ok"], true);
}

#[test]
fn only_ready_work_can_use_a_fresh_one_shot_grant() {
    use super::idle::{Grant, Waiting};
    let plan: Plan = serde_json::from_value(json!({"parallelism":3,"steps":[
        {"id":"running","argv":["a"],"memory_mib":40},
        {"id":"failed","argv":["b"],"memory_mib":40},
        {"id":"blocked","argv":["c"],"memory_mib":40},
        {"id":"later","argv":["d"],"memory_mib":40},
        {"id":"first","argv":["e"],"memory_mib":40},
        {"id":"second","argv":["f"],"memory_mib":40}
    ]}))
    .unwrap();
    let budget = Budget {
        cpu_millicores: 1000,
        command_parallelism: 1,
        hinted_parallelism: 4,
        task_slots: Some(10),
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..two_slots()
    };
    let mut pool = super::Pool::new(&plan, budget).unwrap();
    pool.active.push(0);
    let mut started = [true, true, false, false, false, false];
    let mut pending = Vec::new();
    let mut waiting = Waiting {
        evidence: Default::default(),
        targets: &vec![Target::command(); 6],
        order: &[0, 1, 2, 3, 4, 5],
        deps: &[vec![], vec![], vec![1], vec![0], vec![], vec![]],
        results: &[json!(null), json!({"ok":false})],
        deadline: std::time::Instant::now() + Duration::from_secs(30),
    };
    assert_eq!(waiting.watch(&pool, &started), Some(1000));
    // The sample becomes stale if the quota changes before admission.
    let offer = Some(Grant {
        quota: 1000,
        count: 1,
        percent: 9,
    });
    pool.refresh(Budget {
        cpu_millicores: 500,
        ..budget
    });
    assert_eq!(
        waiting.apply(offer, &mut pool, &mut started, &mut pending),
        None
    );
    pool.refresh(budget);
    assert_eq!(
        waiting.apply(offer, &mut pool, &mut started, &mut pending),
        Some(9)
    );
    assert_eq!(pending, [4]);
    assert_eq!(pool.active, [0, 4]);
    assert_eq!(
        waiting.apply(offer, &mut pool, &mut started, &mut pending),
        None
    );
    pending.clear();
    assert_eq!(
        waiting.apply(None, &mut pool, &mut started, &mut pending),
        None
    );
    // A quiet sample alone cannot justify stacking unknown waiters.
    assert_eq!(waiting.watch(&pool, &started), None);
    // Neither a quiet earlier prerequisite nor CPU work proves that
    // extra commands in this wave are actually waiting.
    let mut observation = json!({"ok":true,"cpu_us":3500,"elapsed_ms":80});
    waiting.evidence.finish(&observation, false);
    assert_eq!(waiting.watch(&pool, &started), None);
    observation["overlap_cpu_percent"] = json!(0);
    for (ok, us) in [(true, 0), (true, 8001), (false, 120)] {
        observation["cpu_us"] = json!(us);
        observation["ok"] = json!(ok);
        waiting.evidence.finish(&observation, false);
        assert_eq!(waiting.watch(&pool, &started), None);
    }
    observation["cpu_us"] = json!(8000);
    observation["ok"] = json!(true);
    waiting.evidence.finish(&observation, false);
    assert_eq!(waiting.watch(&pool, &started), Some(1000));
    waiting.evidence.finish(&observation, true);
    assert_eq!(waiting.watch(&pool, &started), None);
    waiting.evidence.finish(&observation, false);
    assert_eq!(waiting.watch(&pool, &started), Some(1000));
    waiting.deadline = std::time::Instant::now();
    assert_eq!(waiting.watch(&pool, &started), None);
    assert_eq!(
        waiting.apply(offer, &mut pool, &mut started, &mut pending),
        None
    );
    assert_eq!(pool.active, [0, 4]);
}

#[test]
fn a_short_check_can_run_during_long_waits_without_unlocking_a_burst() {
    use super::idle::{Grant, Waiting};
    let plan: Plan = serde_json::from_value(json!({"parallelism":5,"steps":[
        {"id":"a","argv":["a"],"memory_mib":40},
        {"id":"b","argv":["b"],"memory_mib":40},
        {"id":"long","argv":["c"],"memory_mib":40},
        {"id":"blocked","argv":["d"],"memory_mib":40},
        {"id":"quick","argv":["e"],"memory_mib":40}
    ]}))
    .unwrap();
    let budget = Budget {
        cpu_millicores: 1000,
        command_parallelism: 1,
        hinted_parallelism: 5,
        task_slots: Some(10),
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..two_slots()
    };
    let mut pool = super::Pool::new(&plan, budget).unwrap();
    pool.active.extend([0, 1]);
    let mut targets = vec![Target::command(); 5];
    for (t, cost) in targets.iter_mut().zip([900, 600, 500, 130, 140]) {
        t.expected_ms = Some(cost);
    }
    let waiting = Waiting {
        evidence: Default::default(),
        targets: &targets,
        order: &[0, 1, 2, 3, 4],
        deps: &[vec![], vec![], vec![], vec![2], vec![]],
        results: &vec![json!(null); 5],
        deadline: std::time::Instant::now() + Duration::from_secs(30),
    };
    let mut started = [true, true, false, false, false];
    let mut pending = Vec::new();
    assert_eq!(waiting.watch(&pool, &started), Some(1000));
    let grant = Some(Grant {
        quota: 1000,
        count: 2,
        percent: 4,
    });
    assert_eq!(
        waiting.apply(grant, &mut pool, &mut started, &mut pending),
        Some(4)
    );
    assert_eq!(pending, [4]);
    assert_eq!(waiting.watch(&pool, &started), None);
}
