use super::super::{manifest::Pipeline, priority};
use crate::{run::Pool, system::Budget};
use serde_json::{Value, json};
use std::fs;

fn recipe(parallelism: usize, steps: Value) -> Pipeline {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".aos");
    fs::create_dir(&path).unwrap();
    fs::write(
        path.join("ci.json"),
        json!({"version":1,"parallelism":parallelism,"steps":steps}).to_string(),
    )
    .unwrap();
    Pipeline::load(dir.path(), false).unwrap()
}

fn step() -> Value {
    json!({"id":"web","memory_mib":260,"argv":["true"],
         "worker_pool":{"env":"TEST_BUDGET_WORKERS","max":10,"worker_mib":100,"worker_tasks":80,"worker_millicores":400}})
}

fn budget() -> Budget {
    Budget {
        cpu_millicores: 1600,
        share_cpu_remainder: true,
        hinted_parallelism: 16,
        command_parallelism: 2,
        task_slots: Some(400),
        command_memory_mib: Some(700),
        ..Budget::local()
    }
}

#[test]
fn waiting_pool_reserves_each_resource_before_freezing_its_width() {
    let preview = |parallelism, cap| {
        let p = recipe(parallelism, json!([step()]));
        Pool::new(&p.plan, cap)
            .unwrap()
            .ordered_preview(&p.deps, &[0], &priority::threads(&p, &[0]))
            .unwrap()
    };
    let normal = preview(16, budget());
    assert_eq!(normal["thread_plan"]["web"], 4);
    assert_eq!(normal["memory_plan_mib"]["web"], 560);
    for (cap, n) in [
        (
            Budget {
                cpu_millicores: 1599,
                ..budget()
            },
            3,
        ),
        (
            Budget {
                cpu_millicores: 750,
                ..budget()
            },
            1,
        ),
        (
            Budget {
                task_slots: Some(239),
                ..budget()
            },
            2,
        ),
        (
            Budget {
                task_slots: Some(240),
                ..budget()
            },
            3,
        ),
        (
            Budget {
                command_memory_mib: Some(459),
                ..budget()
            },
            2,
        ),
        (
            Budget {
                hinted_parallelism: 1,
                ..budget()
            },
            1,
        ),
    ] {
        assert_eq!(preview(16, cap)["thread_plan"]["web"], n);
    }
    assert_eq!(preview(2, budget())["thread_plan"]["web"], 2);
    let p = recipe(16, json!([step()]));
    for too_small in [
        Budget {
            task_slots: Some(79),
            ..budget()
        },
        Budget {
            cpu_millicores: 399,
            ..budget()
        },
    ] {
        assert!(Pool::new(&p.plan, too_small).is_err());
    }
}

#[test]
fn an_active_pool_keeps_its_fractional_cpu_and_descendant_reservations() {
    let mut web = step();
    web["worker_pool"]["max"] = json!(3);
    let p = recipe(
        16,
        json!([web,{"id":"other","argv":["true"],"cpu_millicores":400,"memory_mib":48},
           {"id":"large","argv":["true"],"cpu_millicores":401,"memory_mib":48}]),
    );
    let plan = priority::threads(&p, &[0, 1, 2]);
    for (tasks, spare) in [(240, false), (241, true)] {
        let mut pool = Pool::new(
            &p.plan,
            Budget {
                task_slots: Some(tasks),
                ..budget()
            },
        )
        .unwrap();
        pool.active.push(0);
        pool.distribute(&[0], &plan.targets);
        assert_eq!(pool.threads(0), 3);
        assert_eq!(pool.fits(&p.plan.steps[1]), spare);
        assert!(!pool.fits(&p.plan.steps[2]));
        pool.refresh(Budget {
            task_slots: Some(1),
            ..budget()
        });
        assert_eq!(pool.fits(&p.plan.steps[1]), spare);
        assert!(!pool.fits(&p.plan.steps[2]));
    }
}

#[test]
fn both_learned_shares_follow_live_limits_and_fit_a_smaller_quota() {
    // All memory and task charges stay the same. A learned wait cannot
    // prevent the last worker from running on a smaller machine.
    let spec = json!([{"id":"probe","argv":["true","@workers"],"memory_mib":260,
        "worker_pool":{"max":10,"worker_tasks":80,"worker_mib":100,"adaptive":true}}]);
    for (millis, normal, learned, wide) in [
        (2000, 2, 4, 5),
        (1600, 2, 3, 5),
        (1499, 2, 2, 5),
        (1000, 1, 2, 4),
        (999, 1, 1, 3),
        (499, 1, 1, 1),
        (100, 1, 1, 1),
    ] {
        let mut p = recipe(16, spec.clone());
        let cap = Budget {
            cpu_millicores: millis,
            share_cpu_remainder: millis > 1000 && millis % 1000 != 0,
            ..budget()
        };
        let width = |p: &Pipeline, cap| {
            let preview = Pool::new(&p.plan, cap)
                .unwrap()
                .ordered_preview(&p.deps, &[0], &priority::threads(p, &[0]))
                .unwrap();
            preview["thread_plan"]["probe"].as_u64().unwrap()
        };
        assert_eq!(width(&p, cap), normal);
        p.plan.steps[0].worker_share = Some(500);
        assert_eq!(width(&p, cap), learned);
        p.plan.steps[0].worker_share = Some(250);
        assert_eq!(width(&p, cap), wide);
        assert_eq!(
            width(
                &p,
                Budget {
                    task_slots: Some(239),
                    ..cap
                }
            ),
            wide.min(2)
        );
        assert_eq!(
            width(
                &p,
                Budget {
                    hinted_parallelism: 1,
                    ..cap
                }
            ),
            1
        );
        assert_eq!(
            width(
                &p,
                Budget {
                    task_slots: Some(159),
                    ..cap
                }
            ),
            1
        );
        assert_eq!(
            width(
                &p,
                Budget {
                    command_memory_mib: Some(359),
                    ..cap
                }
            ),
            1
        );
    }
}

#[test]
fn the_coordinator_is_charged_once_even_when_the_worker_limit_changes() {
    let mut group = step();
    group["worker_pool"]["coordinator_tasks"] = json!(41);
    let p = recipe(10, json!([group]));
    for (slots, expected) in [(121, 1), (360, 3), (361, 4), (440, 4), (441, 5)] {
        let cap = Budget {
            cpu_millicores: 2000,
            share_cpu_remainder: false,
            task_slots: Some(slots),
            ..budget()
        };
        let mut pool = Pool::new(&p.plan, cap).unwrap();
        pool.active.push(0);
        pool.distribute(&[0], &priority::threads(&p, &[0]).targets);
        assert_eq!(pool.threads(0), expected, "{slots} available tasks");
    }
    assert!(
        Pool::new(
            &p.plan,
            Budget {
                task_slots: Some(120),
                ..budget()
            }
        )
        .is_err()
    );
}

mod limits;
mod phases;
