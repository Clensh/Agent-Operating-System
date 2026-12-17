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

pub(super) fn two_slots() -> Budget {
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
    let holds = Default::default();
    let run = scheduler.run_observed(None, &holds, step, |_, _| {}, || returned.take());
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
    let holds = Default::default();
    let run = scheduler.run_observed(None, &holds, step, |_, _| {}, || returned.take());
    let result = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["ok"], true);
}

#[tokio::test]
async fn ready_step_launches_when_transient_live_pressure_clears() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    CALLS.store(0, Ordering::SeqCst);
    fn sample() -> Budget {
        let mut budget = two_slots();
        // Call 0: Scheduler::new initial healthy budget.
        // Call 1: transient headroom dip when `gate` finishes and `second` becomes ready.
        // Call 2+: live headroom recovered.
        if CALLS.fetch_add(1, Ordering::SeqCst) == 1 {
            budget.command_memory_mib = Some(16);
        }
        budget
    }
    let plan: Plan = serde_json::from_value(json!({"parallelism":2,"timeout_ms":2000,"steps":[
        {"id":"first","argv":["first"],"memory_mib":64},
        {"id":"gate","argv":["gate"],"memory_mib":16},
        {"id":"second","argv":["second"],"after":["gate"],"memory_mib":64}
    ]}))
    .unwrap();
    let scheduler = Scheduler::new(&plan, vec![vec![], vec![], vec![1]], sample).unwrap();
    let second_started = tokio::sync::Notify::new();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        scheduler.run(|i, _, _| {
            let second_started = &second_started;
            async move {
                match i {
                    0 => second_started.notified().await,
                    1 => tokio::time::sleep(Duration::from_millis(110)).await,
                    2 => second_started.notify_one(),
                    _ => unreachable!(),
                }
                Ok(json!({"ok":true}))
            }
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["peak_parallelism"], 2);
}

fn constrained() -> Budget {
    Budget {
        command_memory_mib: Some(16),
        ..two_slots()
    }
}

#[tokio::test]
async fn idle_pressure_keeps_the_heavy_step_ready_while_a_smaller_check_runs() {
    let plan: Plan = serde_json::from_value(json!({"steps":[
        {"id":"gate","argv":["gate"],"memory_mib":16},
        {"id":"compile","argv":["compile"],"after":["gate"],"memory_mib":96},
        {"id":"lint","argv":["lint"],"after":["gate"],"memory_mib":16},
        {"id":"pack","argv":["pack"],"after":["compile"],"memory_mib":16}
    ]}))
    .unwrap();
    let mut scheduler =
        Scheduler::new(&plan, vec![vec![], vec![0], vec![0], vec![1]], two_slots).unwrap();
    scheduler.pool.refresh(constrained());
    let launches = std::cell::RefCell::new(Vec::new());
    let page = scheduler
        .run(|i, _, _| {
            launches.borrow_mut().push(i);
            async move { Ok(json!({"ok": i != 1})) }
        })
        .await
        .unwrap();
    assert_eq!(*launches.borrow(), [0, 2, 1]);
    assert_eq!(page["steps"][3]["blocked_by"], "compile");
    assert_eq!(page["steps"][1]["ok"], false);
    assert_eq!(page["steps"][2]["ok"], true);
    assert!(page["steps"][1].get("skipped").is_none());
}

#[tokio::test]
async fn idle_pressure_samples_again_without_restarting_a_completed_step() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CHECKS: AtomicUsize = AtomicUsize::new(0);
    CHECKS.store(0, Ordering::Relaxed);
    let plan: Plan = serde_json::from_value(json!({"steps":[
        {"id":"gate","argv":["gate"],"memory_mib":16},
        {"id":"check","argv":["check"],"memory_mib":96,"after":["gate"]}
    ]}))
    .unwrap();
    let mut scheduler = Scheduler::new(&plan, vec![vec![], vec![0]], two_slots).unwrap();
    scheduler.pool.refresh(constrained());
    scheduler.sample = super::Samples::Read(|| {
        if CHECKS.fetch_add(1, Ordering::Relaxed) == 0 {
            constrained()
        } else {
            two_slots()
        }
    });
    let launched = Cell::new(0);
    let page = scheduler
        .run(|i, _, _| {
            assert_eq!(i, launched.get());
            if i == 1 {
                assert!(CHECKS.load(Ordering::Relaxed) >= 2);
            }
            launched.set(i + 1);
            async { Ok(json!({"ok":true})) }
        })
        .await
        .unwrap();
    assert_eq!(page["ok"], true);
    assert_eq!(launched.get(), 2);
    assert!(page["recovery_wait_ms"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn idle_pressure_obeys_the_deadline_and_preserves_dependency_failures() {
    let plan: Plan = serde_json::from_value(json!({"timeout_ms":25,"steps":[
        {"id":"gate","argv":["gate"],"memory_mib":16},
        {"id":"heavy","argv":["heavy"],"memory_mib":96,"after":["gate"]},
        {"id":"pack","argv":["pack"],"after":["heavy"],"memory_mib":16}
    ]}))
    .unwrap();
    let mut scheduler = Scheduler::new(&plan, vec![vec![], vec![0], vec![1]], two_slots).unwrap();
    scheduler.pool.refresh(constrained());
    scheduler.sample = super::Samples::Read(constrained);
    let run = scheduler.run(|i, _, _| async move {
        assert_eq!(i, 0);
        Ok(json!({"ok":true}))
    });
    let page = tokio::time::timeout(Duration::from_secs(1), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page["ok"], false);
    assert_eq!(page["steps"][0]["ok"], true);
    assert_eq!(page["steps"][1]["reason"], "Plan deadline reached");
    assert_eq!(page["steps"][2]["blocked_by"], "heavy");
}
