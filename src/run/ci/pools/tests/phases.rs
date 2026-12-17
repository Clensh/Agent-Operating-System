use super::{Budget, Pool, budget, json, priority, recipe};

/// One program runs disjoint phases. The coordinator uses 60 MiB plus
/// the most expensive worker. A heavy phase can use at most two workers.
fn phases() -> serde_json::Value {
    json!({"id":"mixed","argv":["true"],"memory_mib":260,
        "worker_pool":{"max":8,"worker_mib":200,"worker_tasks":6,"coordinator_tasks":8,
            "env":[{"name":"HEAVY_WORKERS","max":2},
                   {"name":"LIGHT_WORKERS","max":8,"worker_mib":40}]}})
}

fn cap(mib: u64, cores: usize) -> Budget {
    Budget {
        cpu_millicores: cores * 1000,
        share_cpu_remainder: false,
        command_memory_mib: Some(mib),
        command_parallelism: cores,
        memory_pressure_10s: 0.,
        io_pressure_10s: 0.,
        ..budget()
    }
}

#[test]
fn sequential_phases_grant_each_its_highest_safe_width() {
    let p = recipe(16, json!([phases()]));
    let targets = priority::threads(&p, &[0]);
    let workers = p.recipes[0].worker_pool.as_ref().unwrap();
    assert!(Pool::new(&p.plan, cap(259, 8)).is_err());
    for (mib, cores, heavy, light, reserved) in [
        (260, 8, 1, 5, 260),
        (299, 8, 1, 5, 260),
        (300, 8, 1, 6, 300),
        (379, 8, 1, 7, 340),
        (400, 8, 1, 8, 380),
        (459, 8, 1, 8, 380),
        (460, 8, 2, 8, 460),
        (460, 2, 2, 2, 460),
        (900, 1, 1, 1, 260),
    ] {
        let mut pool = Pool::new(&p.plan, cap(mib, cores)).unwrap();
        pool.active.push(0);
        pool.distribute(&[0], &targets.targets);
        let width = pool.threads(0);
        let amount = pool.allocation(0).memory_mib;
        let result = workers.report(pool.allocation(0));
        assert_eq!((width, amount), (light, reserved), "{mib} MiB {cores} CPUs");
        assert_eq!(
            result["phase_workers"],
            json!({"HEAVY_WORKERS":heavy,"LIGHT_WORKERS":light})
        );
        assert_eq!(result["reserved_tasks"], 8 + 6 * width);
    }
}

#[test]
fn light_phases_never_borrow_a_siblings_memory_or_exceed_process_limits() {
    let p = recipe(
        16,
        json!([phases(),{"id":"sibling","memory_mib":121,"argv":["true"],"threads":1}]),
    );
    let plan = priority::threads(&p, &[0, 1]);
    let result = |b| {
        Pool::new(&p.plan, b)
            .unwrap()
            .ordered_preview(&p.deps, &[0, 1], &plan)
            .unwrap()
    };
    let preview = result(cap(500, 10));
    assert_eq!(preview["thread_plan"]["mixed"], 7);
    assert_eq!(preview["memory_plan_mib"]["mixed"], 340);
    assert_eq!(preview["worker_limits"]["mixed"], "memory");
    let preview = result(Budget {
        task_slots: Some(8 + 6 * 3 + 1),
        ..cap(900, 10)
    });
    assert_eq!(preview["thread_plan"]["mixed"], 3);
    assert_eq!(preview["worker_limits"]["mixed"], "tasks");
    assert_eq!(preview["memory_plan_mib"]["mixed"], 460);
}

/// Exhaust the useful memory boundaries for phases whose relative costs
/// change twice as the lighter workers reach their individual caps.
#[test]
fn phase_allocations_match_an_independent_bound_after_a_live_resample() {
    let mut recipe_data = phases();
    recipe_data["worker_pool"]["env"] = json!([
        {"name":"CONVERT_WORKERS","max":3,"worker_mib":27},
        {"name":"ANALYZE_WORKERS","max":8,"worker_mib":97},
        {"name":"PREVIEW_WORKERS","max":4}]);
    let p = recipe(16, json!([recipe_data]));
    let targets = priority::threads(&p, &[0]);
    let workers = p.recipes[0].worker_pool.as_ref().unwrap();
    let base = cap(920, 8);
    for cores in [1, 2, 3, 4, 6, 8] {
        for available in (200..=805)
            .step_by(7)
            .chain([290, 291, 399, 400, 581, 582, 599, 600, 775, 776, 799, 800])
        {
            let b = Budget {
                cpu_millicores: cores * 1000,
                command_parallelism: cores,
                command_memory_mib: Some(available + 60),
                ..base
            };
            for (initial, live) in [(base, b), (b, base)] {
                let mut pool = Pool::new(&p.plan, initial).unwrap();
                pool.refresh(live);
                pool.active.push(0);
                pool.distribute(&[0], &targets.targets);
                let a = pool.allocation(0);
                let report = workers.report(a);
                let expected =
                    |max: usize, mib: u64| max.min(cores).min((available / mib) as usize);
                let small = expected(3, 27);
                let medium = expected(8, 97);
                let large = expected(4, 200);
                assert_eq!(a.threads, small.max(medium).max(large));
                assert_eq!(
                    report["phase_workers"],
                    json!({
                        "CONVERT_WORKERS":small,
                        "ANALYZE_WORKERS":medium,
                        "PREVIEW_WORKERS":large
                    })
                );
                assert_eq!(
                    a.memory_mib,
                    60 + (small * 27).max(medium * 97).max(large * 200) as u64
                );
            }
        }
    }
}
/// A light compiler process can have many threads. A large in-memory check
/// can have just one. Both dimensions must fit the *same* real worker.
#[test]
fn independent_phase_sizes_use_one_joint_memory_and_task_reservation() {
    let mut mixed = phases();
    mixed["worker_pool"]["env"] = json!([
        {"name":"MANY_WORKERS","max":8,"worker_mib":40},
        {"name":"LARGE_WORKERS","max":6,"worker_tasks":1},
        {"name":"BALANCED_WORKERS","max":5,"worker_mib":105,"worker_tasks":4}]);
    let p = recipe(16, json!([mixed]));
    let targets = priority::threads(&p, &[0]);
    let workers = p.recipes[0].worker_pool.as_ref().unwrap();
    for cores in [1, 3, 5, 8] {
        for mem in [
            200, 209, 210, 239, 240, 399, 400, 525, 599, 600, 799, 1199, 1200,
        ] {
            for slots in 6..=49 {
                let b = Budget {
                    task_slots: Some(8 + slots),
                    ..cap(60 + mem, cores)
                };
                let mut pool = Pool::new(&p.plan, b).unwrap();
                pool.active.push(0);
                pool.distribute(&[0], &targets.targets);
                let grant = pool.allocation(0);
                let report = workers.report(grant);
                let expected = |max: usize, mib: u64, tasks: u64| {
                    (1..=max.min(cores))
                        .rev()
                        .find(|&n| n as u64 * mib <= mem && n as u64 * tasks <= slots)
                        .unwrap()
                };
                let many = expected(8, 40, 6);
                let large = expected(6, 200, 1);
                let balanced = expected(5, 105, 4);
                assert_eq!(
                    report["phase_workers"],
                    json!({
                        "MANY_WORKERS":many,"LARGE_WORKERS":large,"BALANCED_WORKERS":balanced
                    }),
                    "{cores} cores, {mem} MiB, {slots} tasks"
                );
                assert_eq!(grant.threads, many.max(large).max(balanced));
                assert_eq!(
                    grant.memory_mib,
                    60 + (many * 40).max(large * 200).max(balanced * 105) as u64
                );
                assert_eq!(
                    report["reserved_tasks"],
                    8 + (many * 6).max(large).max(balanced * 4)
                );
                if slots == 6 && mem == 200 && cores == 8 {
                    assert_eq!(grant.threads, 1);
                }
            }
        }
    }
}

#[test]
fn phased_siblings_respect_one_shared_task_ceiling() {
    let mut spec = phases();
    spec["worker_pool"]["env"][1]["worker_tasks"] = json!(2);
    let mut other = spec.clone();
    other["id"] = json!("second");
    let p = recipe(16, json!([spec, other]));
    let targets = priority::threads(&p, &[0, 1]);
    let mut pool = Pool::new(
        &p.plan,
        Budget {
            task_slots: Some(34),
            ..cap(1500, 16)
        },
    )
    .unwrap();
    pool.active.extend([0, 1]);
    pool.distribute(&[0, 1], &targets.targets);
    let mut reserved = 0;
    for i in [0, 1] {
        let grant = pool.allocation(i);
        let report = p.recipes[i].worker_pool.as_ref().unwrap().report(grant);
        assert!(matches!(grant.threads, 4 | 5));
        assert_eq!(report["phase_workers"]["HEAVY_WORKERS"], 1);
        assert_eq!(report["task_limited_phases"], json!(["HEAVY_WORKERS"]));
        reserved += report["reserved_tasks"].as_u64().unwrap();
    }
    assert_eq!(reserved, 34);
}
