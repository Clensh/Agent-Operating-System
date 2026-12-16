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
