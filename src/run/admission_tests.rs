use super::*;

#[test]
fn explicit_group_costs_can_fit_two_cpus_under_the_generic_command_floor() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"suite","argv":["suite"],"memory_mib":84}
    ]}))
    .unwrap();
    let mut budget = Budget {
        cpu_millicores: 2000,
        share_cpu_remainder: false,
        command_parallelism: 1,
        hinted_parallelism: 6,
        task_slots: Some(24),
        command_memory_mib: Some(106),
        ..Budget::local()
    };
    let run = |cap: Budget, target: Target| {
        let mut pool = Pool::new(&plan, cap).unwrap();
        pool.active.push(0);
        pool.distribute(&[0], &[target]);
        (pool.threads(0), pool.allocation(0).memory_mib)
    };
    let small = || Target::suite(4, 84, 48, false);
    assert_eq!(run(budget, small()), (2, 96));
    assert_eq!(run(budget, Target::build(4)), (1, 84));
    assert_eq!(run(budget, Target::suite(4, 84, 54, false)), (1, 84));
    budget.hinted_parallelism = 1;
    assert_eq!(run(budget, small()), (1, 84));
    budget.hinted_parallelism = 6;
    budget.cpu_millicores = 1500;
    assert_eq!(run(budget, small()), (1, 84));
    budget.share_cpu_remainder = true;
    assert_eq!(run(budget, small()), (2, 96));
    budget.task_slots = Some(1);
    assert_eq!(run(budget, small()), (1, 84));
}

#[test]
fn mixed_static_groups_charge_the_combination_that_fits() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"mix","argv":["suite"],"memory_mib":204}
    ]}))
    .unwrap();
    // Four MiB shared. Prefer the largest pair, then one large group
    // and a companion, then two smaller groups within the paid amount.
    for (available, slots, reserved) in [
        (204, 2, 204),
        (215, 2, 204),
        (216, 2, 216),
        (359, 2, 216),
        (364, 2, 364),
        (512, 2, 364),
    ] {
        let cap = Budget {
            cpu_millicores: 2000,
            command_parallelism: 2,
            hinted_parallelism: 4,
            command_memory_mib: Some(available),
            task_slots: Some(8),
            ..Budget::local()
        };
        let mut pool = Pool::new(&plan, cap).unwrap();
        pool.active.extend([0]);
        pool.distribute(&[0], &[Target::mixed(4, 200, &[200, 160, 20, 12], false)]);
        assert_eq!(
            (pool.threads(0), pool.allocation(0).memory_mib),
            (slots, reserved),
            "available {available}"
        );
    }
}

#[test]
fn concurrent_static_suites_cannot_charge_the_same_command_permit_twice() {
    let p: Plan = serde_json::from_value(json!({"parallelism":3,"steps":[
        {"id":"left","argv":["suite"],"memory_mib":90},
        {"id":"right","argv":["suite"],"memory_mib":90},
    ]}))
    .unwrap();
    let limit = Budget {
        cpu_millicores: 8000,
        command_parallelism: 8,
        hinted_parallelism: 8,
        command_memory_mib: Some(1024),
        task_slots: Some(10),
        ..Budget::local()
    };
    let scale = Target::suite(5, 90, 90, false);
    let mut pool = Pool::new(&p, limit).unwrap();
    pool.active.extend([0, 1]);
    pool.distribute(&[0, 1], &[scale.clone(), scale.clone()]);
    assert_eq!((pool.threads(0), pool.threads(1)), (2, 1));
    assert_eq!(pool.allocation(0).memory_mib, 180);

    // Independent compiler threads do not consume additional permits.
    let mut pool = Pool::new(&p, limit).unwrap();
    pool.active.extend([0, 1]);
    pool.distribute(&[0, 1], &[Target::build(2), scale]);
    assert_eq!((pool.threads(0), pool.threads(1)), (2, 2));
}

#[test]
fn reserve_whole_waiting_groups_only_after_paid_cpu_slots() {
    let p: Plan = serde_json::from_value(json!({"parallelism":8,"steps":[
        {"id":"suite","argv":["suite"],"memory_mib":100},
        {"id":"cc","argv":["cc"],"memory_mib":100}
    ]}))
    .unwrap();
    for (total, expected) in [(584, 100), (633, 100), (634, 150), (1000, 400)] {
        let b = Budget {
            cpu_millicores: 4000,
            command_parallelism: 4,
            hinted_parallelism: 8,
            command_memory_mib: Some(total),
            task_slots: Some(12),
            ..Budget::local()
        };
        let mut pool = Pool::new(&p, b).unwrap();
        pool.active.extend([0, 1]);
        pool.distribute(
            &[0, 1],
            &[Target::suite(8, 100, 50, true), Target::build(2)],
        );
        assert_eq!(pool.threads(0), 2);
        assert_eq!(pool.threads(1), 2);
        assert_eq!(pool.allocation(0).memory_mib, expected);
        assert_eq!(pool.allocation(1).memory_mib, 484);
    }
}

#[test]
fn new_work_recovers_after_a_stall_without_exceeding_the_initial_budget() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":2,"steps":[
        {"id":"guard","argv":["check"]},
        {"id":"a","argv":["lint"]},
        {"id":"b","argv":["make"],"memory_mib":128},
        {"id":"c","argv":["test"]}
    ]}))
    .unwrap();
    let busy = Budget {
        cpu_millicores: 2000,
        command_parallelism: 1,
        hinted_parallelism: 1,
        command_memory_mib: Some(512),
        task_slots: Some(3),
        io_pressure_10s: 9.,
        share_cpu_remainder: false,
        ..Budget::local()
    };
    let clear = Budget {
        cpu_millicores: 4000,
        command_parallelism: 4,
        hinted_parallelism: 8,
        command_memory_mib: Some(4096),
        io_pressure_10s: 0.,
        ..busy
    };
    let mut pool = Pool::new(&plan, busy).unwrap();
    pool.active.push(0);
    pool.distribute(&[0], &[4, 1, 4, 1].map(Target::build));
    assert_eq!(pool.threads(0), 1);
    assert!(!pool.fits(&plan.steps[1]));
    pool.active.clear();
    pool.refresh(clear);
    assert_eq!(pool.limit, 2);
    pool.active.push(1);
    assert!(pool.fits(&plan.steps[2]));
    pool.refresh(busy);
    assert!(!pool.fits(&plan.steps[2]));
    pool.active.clear();
    pool.refresh(clear);
    pool.active.push(2);
    pool.distribute(&[2], &[4, 1, 4, 1].map(Target::build));
    assert_eq!(pool.threads(2), 2);
    assert!(!pool.fits(&plan.steps[3]));
}

#[test]
fn combine_thread_reservations_and_share_new_headroom_once() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"a","argv":["make"],"threads":6,"memory_mib":1024},
        {"id":"b","argv":["make"],"threads":6,"memory_mib":1024},
        {"id":"c","argv":["lint"],"threads":2,"memory_mib":384},
        {"id":"d","argv":["lint"],"threads":2,"memory_mib":384}
    ]}))
    .unwrap();
    let limit = Budget {
        cpu_millicores: 16_000,
        hinted_parallelism: 4,
        command_memory_mib: Some(4096),
        task_slots: Some(10),
        ..Budget::local()
    };
    let mut pool = Pool::new(&plan, limit).unwrap();
    pool.active.push(0);
    assert!(!pool.fits(&plan.steps[1]));
    pool.refresh(Budget {
        command_memory_mib: Some(512),
        task_slots: Some(4),
        ..limit
    });
    assert!(pool.fits(&plan.steps[2]));
    pool.active.push(2);
    assert!(!pool.fits(&plan.steps[3]));
    pool.refresh(Budget {
        command_memory_mib: Some(512),
        task_slots: Some(2),
        ..limit
    });
    assert!(pool.fits(&plan.steps[3]));
}

#[test]
fn explicit_io_reservations_fill_fractional_cpu_without_displacing_a_build() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":8,"steps":[
        {"id":"a","argv":["true"],"cpu_millicores":100,"memory_mib":16},
        {"id":"b","argv":["true"],"cpu_millicores":120,"memory_mib":32},
        {"id":"c","argv":["true"],"cpu_millicores":100,"memory_mib":16},
        {"id":"d","argv":["true"]}
    ]}))
    .unwrap();
    let limit = Budget {
        cpu_millicores: 250,
        command_parallelism: 1,
        hinted_parallelism: 4,
        command_memory_mib: Some(70),
        task_slots: Some(28),
        ..Budget::local()
    };
    let mut pool = Pool::new(&plan, limit).unwrap();
    pool.active.push(0);
    assert!(pool.fits(&plan.steps[1]));
    pool.current.hinted_parallelism = 1;
    assert!(!pool.fits(&plan.steps[1]));
    let result = Pool::new(&plan, limit)
        .unwrap()
        .preview(&vec![vec![]; 4])
        .unwrap();
    assert_eq!(result["waves"], json!([["a", "b"], ["c"], ["d"]]));
}

#[test]
fn backfill_small_steps_and_recheck_spare_memory() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"compile","argv":["cargo","build"],"threads":3,"memory_mib":2000},
        {"id":"link","argv":["cc"],"threads":1,"memory_mib":512},
        {"id":"fmt","argv":["cargo","fmt"],"memory_mib":128}
    ]}))
    .unwrap();
    let limit = Budget {
        cpu_millicores: 4000,
        command_parallelism: 4,
        hinted_parallelism: 8,
        command_memory_mib: Some(2304),
        task_slots: Some(128),
        ..Budget::local()
    };
    let mut pool = Pool::new(&plan, limit).unwrap();
    pool.active.push(0);
    assert!(!pool.fits(&plan.steps[1]));
    assert!(pool.fits(&plan.steps[2]));
    pool.current.command_memory_mib = Some(80);
    assert!(!pool.fits(&plan.steps[2]));
    assert!(Pool::new(&plan, pool.current).is_err());
    let preview = Pool::new(&plan, limit)
        .unwrap()
        .preview(&[vec![], vec![], vec![]])
        .unwrap();
    assert_eq!(preview["waves"], json!([["compile", "fmt"], ["link"]]));
}

#[test]
fn ci_uses_the_fractional_tail_without_changing_explicit_reservations() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"a","argv":["make"]},
        {"id":"b","argv":["make"]},
        {"id":"c","argv":["lint"]},
        {"id":"d","argv":["test"],"cpu_millicores":600},
        {"id":"e","argv":["test"],"cpu_millicores":500}
    ]}))
    .unwrap();
    let limit = Budget {
        cpu_millicores: 1500,
        command_parallelism: 2,
        share_cpu_remainder: true,
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        hinted_parallelism: 4,
        command_memory_mib: Some(640),
        task_slots: Some(16),
        ..Budget::local()
    };
    let mut pool = Pool::new(&plan, limit).unwrap();
    pool.active.push(0);
    assert!(pool.fits(&plan.steps[1]));
    assert!(!pool.fits(&plan.steps[3]));
    assert!(pool.fits(&plan.steps[4]));
    pool.active.push(1);
    assert!(!pool.fits(&plan.steps[2]));
    pool.active.pop();
    pool.refresh(Budget {
        share_cpu_remainder: false,
        ..limit
    });
    assert!(!pool.fits(&plan.steps[1]));
    pool.refresh(limit);
    pool.distribute(&[0], &std::array::from_fn::<_, 5, _>(|_| Target::build(2)));
    assert_eq!(pool.threads(0), 2);
    assert!(!pool.fits(&plan.steps[4]));

    // A cold setup can overload disk briefly under a fractional quota.
    // Once the stall has ended, allow two automatic slots again. Preserve
    // both exact reservations and the smaller of the two CPU limits.
    let stalled = Budget {
        command_parallelism: 1,
        hinted_parallelism: 1,
        share_cpu_remainder: false,
        io_pressure_10s: 9.,
        ..limit
    };
    let recovered = |initial, live| {
        let mut pool = Pool::new(&plan, initial).unwrap();
        pool.refresh(live);
        pool.active.push(0);
        (pool.fits(&plan.steps[1]), pool.fits(&plan.steps[3]))
    };
    assert_eq!(recovered(stalled, stalled), (false, false));
    assert_eq!(recovered(stalled, limit), (true, false));
    assert_eq!(recovered(limit, stalled), (false, false));
    for initial in [
        Budget {
            cpu_millicores: 950,
            ..stalled
        },
        Budget {
            io_pressure_10s: 0.,
            ..stalled
        },
    ] {
        assert_eq!(recovered(initial, limit), (false, false));
    }
}

#[test]
fn idle_time_can_only_be_shared_by_unreserved_independent_commands() {
    let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
        {"id":"a","argv":["a"],"exclusive":"db"},
        {"id":"b","argv":["b"]},
        {"id":"small","argv":["c"],"memory_mib":39},
        {"id":"large","argv":["d"],"memory_mib":40},
        {"id":"edit","argv":["e"],"memory_mib":1,"exclusive":"db"},
        {"id":"thread","argv":["f"],"memory_mib":1,"threads":1},
        {"id":"cpu","argv":["g"],"memory_mib":1,"cpu_millicores":50},
        {"id":"prepare","argv":["h"],"memory_mib":1}
    ]}))
    .unwrap();
    let budget = Budget {
        cpu_millicores: 2000,
        command_parallelism: 2,
        hinted_parallelism: 6,
        command_memory_mib: Some(295),
        task_slots: Some(6),
        memory_pressure_10s: 0.,
        io_pressure_10s: 0.,
        ..Budget::local()
    };
    let mut pool = Pool::new(&plan, budget).unwrap();
    let mut targets = vec![Target::command(); plan.steps.len()];
    targets[7] = Target::build(1);
    pool.active.extend([0, 1]);
    assert!(!pool.fits(&plan.steps[2]));
    assert_eq!(pool.idle_quota(&targets), Some(2000));
    assert!(pool.can_overlap(2, &targets));
    for i in 3..8 {
        assert!(!pool.can_overlap(i, &targets), "step {i}");
    }
    pool.refresh(Budget {
        command_memory_mib: Some(38),
        ..budget
    });
    assert!(!pool.can_overlap(2, &targets));
    pool.refresh(Budget {
        task_slots: Some(0),
        ..budget
    });
    assert!(!pool.can_overlap(2, &targets));
    pool.refresh(Budget {
        io_pressure_10s: 6.,
        ..budget
    });
    assert_eq!(pool.idle_quota(&targets), None);
    pool.refresh(budget);
    for i in [5, 6, 7] {
        pool.active[0] = i;
        assert_eq!(pool.idle_quota(&targets), None);
    }
    pool.active[0] = 0;
    assert_eq!(pool.idle_quota(&[]), None);
}

#[test]
fn repeated_waits_can_fill_a_small_host_without_unbounded_fanout() {
    let count = 12;
    let steps: Vec<_> = (0..count)
        .map(|i| json!({"id":i.to_string(),"argv":["cmd"],"memory_mib":16}))
        .collect();
    let plan: Plan = serde_json::from_value(json!({"parallelism":count,"steps":steps})).unwrap();
    let targets = vec![Target::command(); count];
    for (cpu, max) in [
        (249, 0),
        (250, 4),
        (500, 8),
        (1000, 8),
        (2000, 8),
        (3000, 12),
    ] {
        let b = Budget {
            cpu_millicores: cpu,
            command_memory_mib: Some(1024),
            task_slots: Some(100),
            hinted_parallelism: 16,
            memory_pressure_10s: 0.,
            io_pressure_10s: 0.,
            ..Budget::local()
        };
        let mut pool = Pool::new(&plan, b).unwrap();
        for n in 0..=count {
            assert_eq!(
                pool.idle_quota(&targets).is_some(),
                n >= (cpu / 1000).max(1) && n < max,
                "{n} active at {cpu}m"
            );
            if n < count {
                pool.active.push(n);
            }
        }
    }
}
