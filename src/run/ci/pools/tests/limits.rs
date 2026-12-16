use super::{Budget, Pool, budget, json, priority, recipe, step};

#[test]
fn an_early_stall_must_not_serialize_a_later_worker_pool() {
    let pipeline = recipe(16, json!([step()]));
    let targets = priority::threads(&pipeline, &[0]);
    let stalled = Budget {
        command_parallelism: 1,
        hinted_parallelism: 1,
        io_pressure_10s: 9.,
        memory_pressure_10s: 0.,
        ..budget()
    };
    let clear = Budget {
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..budget()
    };
    let run = |initial, live| {
        let mut pool = Pool::new(&pipeline.plan, initial).unwrap();
        pool.refresh(live);
        pool.active.push(0);
        pool.distribute(&[0], &targets.targets);
        pool.threads(0)
    };
    assert_eq!(run(stalled, stalled), 1);
    assert_eq!(run(clear, stalled), 1);
    assert_eq!(run(stalled, clear), 4);
    assert_eq!(
        run(
            Budget {
                memory_pressure_10s: 6.,
                io_pressure_10s: 0.,
                ..stalled
            },
            clear
        ),
        4
    );
    for limited in [
        Budget {
            command_memory_mib: Some(459),
            ..stalled
        },
        Budget {
            task_slots: Some(239),
            ..stalled
        },
        Budget {
            cpu_millicores: 1199,
            ..stalled
        },
    ] {
        assert_eq!(run(limited, clear), 2);
    }
    for limited in [
        Budget {
            command_memory_mib: Some(459),
            ..clear
        },
        Budget {
            task_slots: Some(239),
            ..clear
        },
        Budget {
            cpu_millicores: 1199,
            ..clear
        },
        Budget {
            hinted_parallelism: 2,
            ..clear
        },
    ] {
        assert_eq!(run(stalled, limited), 2);
    }
}

#[test]
fn the_plan_attributes_the_limit_to_a_real_reservation() {
    let budget = Budget {
        io_pressure_10s: 0.,
        memory_pressure_10s: 0.,
        ..budget()
    };
    let reason = |n, cap, target| {
        let p = recipe(n, json!([target]));
        let plan = Pool::new(&p.plan, cap)
            .unwrap()
            .ordered_preview(&p.deps, &[0], &priority::threads(&p, &[0]))
            .unwrap();
        plan["worker_limits"]["web"].clone()
    };
    assert_eq!(reason(8, budget, step()), "cpu");
    assert_eq!(reason(3, budget, step()), "parallelism");
    assert_eq!(
        reason(
            8,
            Budget {
                task_slots: Some(239),
                ..budget
            },
            step()
        ),
        "tasks"
    );
    assert_eq!(
        reason(
            8,
            Budget {
                command_memory_mib: Some(458),
                ..budget
            },
            step()
        ),
        "memory"
    );
    for (io, mem, why) in [(7., 0., "io_pressure"), (0., 3., "memory_pressure")] {
        assert_eq!(
            reason(
                8,
                Budget {
                    hinted_parallelism: 1,
                    io_pressure_10s: io,
                    memory_pressure_10s: mem,
                    ..budget
                },
                step()
            ),
            why
        );
    }
    let mut capped = step();
    capped["worker_pool"]["max"] = json!(4);
    assert!(reason(8, budget, capped).is_null());
}

#[test]
fn a_quiet_interval_can_help_only_the_sole_pending_worker_pool() {
    // Measured on a quota-limited job after a 384 MiB CPU-only digest.
    // The full-stall counter did not move, but avg10 was still 7.78%.
    let stalled = Budget {
        command_parallelism: 1,
        hinted_parallelism: 1,
        io_pressure_10s: 7.78,
        memory_pressure_10s: 0.,
        share_cpu_remainder: false,
        ..budget()
    };
    let pool_width = |parallel, pipeline_steps, cap, quiet| {
        let p = recipe(parallel, pipeline_steps);
        let ids = (0..p.plan.steps.len()).collect::<Vec<_>>();
        let t = priority::threads(&p, &ids);
        let mut pool = Pool::new(&p.plan, stalled).unwrap();
        pool.refresh(cap);
        pool.active.push(0);
        let report = pool.distribute_live(&[0], &t.targets, quiet);
        let first = pool.threads(0);
        if p.plan.steps.len() == 2 {
            pool.active.clear();
            pool.active.push(1);
            pool.distribute(&[1], &t.targets);
            assert_eq!(pool.threads(1), 1, "the permission was reused");
        }
        (first, report)
    };
    let mut second = step();
    second["id"] = json!("next");
    assert_eq!(
        pool_width(12, json!([step(), second]), stalled, true),
        (4, Some(0))
    );
    assert_eq!(pool_width(12, json!([step()]), stalled, false), (1, None));
    assert_eq!(pool_width(1, json!([step()]), stalled, true), (1, None));
    for (cap, n) in [
        (
            Budget {
                task_slots: Some(239),
                ..stalled
            },
            2,
        ),
        (
            Budget {
                cpu_millicores: 1199,
                ..stalled
            },
            2,
        ),
        (
            Budget {
                command_memory_mib: Some(459),
                ..stalled
            },
            2,
        ),
        (
            Budget {
                memory_pressure_10s: 2.1,
                ..stalled
            },
            1,
        ),
        (
            Budget {
                io_pressure_10s: 10.1,
                ..stalled
            },
            1,
        ),
    ] {
        assert_eq!(pool_width(12, json!([step()]), cap, true).0, n);
    }
    let p = recipe(12, json!([step(), second]));
    let t = priority::threads(&p, &[0, 1]);
    let mut siblings = Pool::new(&p.plan, stalled).unwrap();
    siblings.active.extend([0, 1]);
    assert_eq!(siblings.distribute_live(&[1], &t.targets, true), None);
    assert_eq!(siblings.threads(1), 1);

    let mut automatic = step();
    automatic["worker_pool"]
        .as_object_mut()
        .unwrap()
        .remove("worker_millicores");
    assert_eq!(pool_width(12, json!([automatic]), stalled, true), (1, None));
}
