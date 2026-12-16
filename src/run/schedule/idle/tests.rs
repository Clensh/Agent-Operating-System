use super::super::{Pool, tests::two_slots};
use super::{Grant, Waiting};
use crate::{
    run::{Plan, admission::Target},
    system::Budget,
};
use serde_json::json;
use std::time::Duration;

#[test]
fn only_ready_work_can_use_a_fresh_one_shot_grant() {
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
    let mut pool = Pool::new(&plan, budget).unwrap();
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
    assert_eq!(waiting.watch(&pool, &started).map(|w| w.quota), Some(1000));
    // The sample becomes stale if the quota changes before admission.
    let offer = Some(Grant {
        quota: 1000,
        count: 1,
        percent: 9,
        fractional: false,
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
    assert_eq!(waiting.watch(&pool, &started).map(|w| w.quota), Some(1000));
    waiting.evidence.finish(&observation, true);
    assert_eq!(waiting.watch(&pool, &started), None);
    waiting.evidence.finish(&observation, false);
    assert_eq!(waiting.watch(&pool, &started).map(|w| w.quota), Some(1000));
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
    let mut pool = Pool::new(&plan, budget).unwrap();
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
    assert_eq!(waiting.watch(&pool, &started).map(|w| w.quota), Some(1000));
    let grant = Some(Grant {
        quota: 1000,
        count: 2,
        percent: 4,
        fractional: false,
    });
    assert_eq!(
        waiting.apply(grant, &mut pool, &mut started, &mut pending),
        Some(4)
    );
    assert_eq!(pending, [4]);
    assert_eq!(waiting.watch(&pool, &started), None);
}

#[test]
fn previous_waits_may_spend_measured_capacity_only_while_they_fit() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":5,"steps":[
        {"id":"timer","argv":["a"],"memory_mib":40},
        {"id":"busy","argv":["b"],"memory_mib":40},
        {"id":"large","argv":["c"],"memory_mib":150},
        {"id":"fixed","argv":["d"],"memory_mib":40,"threads":1},
        {"id":"quiet","argv":["e"],"memory_mib":40}
    ]}))
    .unwrap();
    let budget = Budget {
        cpu_millicores: 1000,
        command_parallelism: 1,
        hinted_parallelism: 5,
        task_slots: Some(5),
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..two_slots()
    };
    let mut pool = Pool::new(&plan, budget).unwrap();
    pool.active.push(0);
    let mut targets = vec![Target::command(); 5];
    for i in [0, 2, 3, 4] {
        targets[i].waited = true;
    }
    let policy = Waiting {
        evidence: Default::default(),
        targets: &targets,
        order: &[0, 1, 2, 3, 4],
        deps: &vec![vec![]; 5],
        results: &[],
        deadline: std::time::Instant::now() + Duration::from_secs(2),
    };
    let mut started = [true, false, false, false, false];
    let mut pending = Vec::new();
    assert_eq!(policy.watch(&pool, &started).map(|w| w.quota), Some(1000));
    assert_eq!(
        policy.apply(None, &mut pool, &mut started, &mut pending),
        None
    );
    let grant = Some(Grant {
        quota: 1000,
        count: 1,
        percent: 4,
        fractional: false,
    });
    assert_eq!(
        policy.apply(grant, &mut pool, &mut started, &mut pending),
        Some(4)
    );
    assert_eq!(pending, [4]);
    pending.clear();
    assert_eq!(
        policy.apply(grant, &mut pool, &mut started, &mut pending),
        Some(4)
    );
    assert_eq!(pending, [1]);
    assert_eq!(policy.watch(&pool, &started), None);
}

#[test]
fn a_previously_quiet_graph_cannot_dispatch_a_full_wave_without_current_evidence() {
    let steps: Vec<_> = (0..6)
        .map(|i| json!({"id":i.to_string(),"argv":["cmd"],"memory_mib":10}))
        .collect();
    let plan: Plan = serde_json::from_value(json!({"parallelism":6,"steps":steps})).unwrap();
    let mut pool = Pool::new(
        &plan,
        Budget {
            cpu_millicores: 1000,
            command_parallelism: 1,
            hinted_parallelism: 6,
            task_slots: Some(12),
            io_pressure_10s: 0.,
            memory_pressure_10s: 0.,
            ..two_slots()
        },
    )
    .unwrap();
    let mut targets = vec![Target::command(); 6];
    for t in &mut targets {
        t.waited = true;
        t.expected_ms = Some(450);
    }
    pool.active.extend([0, 1]);
    let policy = Waiting {
        evidence: Default::default(),
        targets: &targets,
        order: &[0, 1, 2, 3, 4, 5],
        deps: &vec![vec![]; 6],
        results: &[],
        deadline: std::time::Instant::now() + Duration::from_secs(2),
    };
    assert_eq!(
        policy.watch(&pool, &[true, true, false, false, false, false]),
        None
    );
}

#[test]
fn prioritise_long_waits_on_a_single_lane_only_when_useful_work_is_ready() {
    let steps: Vec<_> = (0..5)
        .map(|i| json!({"id":i.to_string(),"argv":["cmd"],"memory_mib":10}))
        .collect();
    let plan: Plan = serde_json::from_value(json!({"parallelism":5,"steps":steps})).unwrap();
    let mut pool = Pool::new(
        &plan,
        Budget {
            cpu_millicores: 1000,
            command_parallelism: 1,
            hinted_parallelism: 5,
            task_slots: Some(12),
            io_pressure_10s: 0.,
            memory_pressure_10s: 0.,
            ..two_slots()
        },
    )
    .unwrap();
    let mut targets = vec![Target::command(); 5];
    for (t, cost) in targets.iter_mut().zip([900, 500, 110]) {
        t.waited = true;
        t.expected_ms = Some(cost);
    }
    pool.active.push(0);
    let policy = Waiting {
        evidence: Default::default(),
        targets: &targets,
        order: &[0, 1, 2, 3, 4],
        deps: &vec![vec![]; 5],
        results: &[],
        deadline: std::time::Instant::now() + Duration::from_secs(2),
    };
    assert_eq!(
        policy
            .pick(&pool, &[true, false, false, false, false])
            .unwrap()
            .1,
        1
    );
    assert_eq!(
        policy
            .pick(&pool, &[true, false, false, false, true])
            .unwrap()
            .1,
        2
    );
}
