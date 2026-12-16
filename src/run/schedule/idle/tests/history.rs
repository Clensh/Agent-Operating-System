//! A prior observation can suggest a launch, subject to current constraints.
use super::*;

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
    // Two simultaneous waiters must not take the last place away from
    // runnable work. Memory and task limits can bind independently.
    for constrained in [
        Budget {
            command_memory_mib: Some(70),
            ..budget
        },
        Budget {
            task_slots: Some(1),
            ..budget
        },
        Budget {
            hinted_parallelism: 2,
            ..budget
        },
    ] {
        let mut pair = Pool::new(&plan, budget).unwrap();
        pair.active.push(0);
        pair.refresh(constrained);
        assert_eq!(policy.pick(&pair, &started), Some((1000, 1)));
    }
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
    // Below half a core, a runnable companion can exhaust a whole
    // period before either sleeper wakes.
    let mut tiny = Pool::new(
        &plan,
        Budget {
            cpu_millicores: 250,
            subcore_period_us: Some(100_000),
            ..budget
        },
    )
    .unwrap();
    tiny.active.extend([0, 4]);
    assert_eq!(policy.watch(&tiny, &started), None);
    // With short refills the same measured slack can support a busy
    // command. Reverting the period must revoke that option immediately.
    for (period, candidate) in [
        (Some(10_000), Some((250, 1))),
        (Some(100_000), None),
        (None, None),
    ] {
        tiny.refresh(Budget {
            cpu_millicores: 250,
            subcore_period_us: period,
            ..budget
        });
        assert_eq!(policy.pick(&tiny, &started), candidate);
    }
    tiny.active.pop();
    assert_eq!(
        policy.pick(&tiny, &[true, false, false, false, false]),
        Some((250, 4))
    );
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
    for width in [1, 2, 3] {
        let mut pool = Pool::new(
            &plan,
            Budget {
                cpu_millicores: width * 1000,
                command_parallelism: width,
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
        pool.active.extend(0..=width);
        let mut started = [false; 6];
        started[..=width].fill(true);
        let policy = Waiting {
            evidence: Default::default(),
            targets: &targets,
            order: &[0, 1, 2, 3, 4, 5],
            deps: &vec![vec![]; 6],
            results: &[],
            deadline: std::time::Instant::now() + Duration::from_secs(2),
        };
        assert_eq!(policy.watch(&pool, &started), None);
    }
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
    // With less than half a core, useful work has to wait for the quiet
    // phase to drain. Prove it with a short command even with a backlog.
    pool.refresh(Budget {
        cpu_millicores: 250,
        subcore_period_us: Some(100_000),
        command_parallelism: 1,
        hinted_parallelism: 5,
        task_slots: Some(12),
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..two_slots()
    });
    assert_eq!(
        policy.pick(&pool, &[true, false, false, false, false]),
        Some((250, 2))
    );
}
