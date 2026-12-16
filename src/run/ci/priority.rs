//! Longest downstream chain first. A positive duration keeps this order
//! topological, including when a prerequisite fails before it can launch.
use super::{super::admission::ThreadPlan, manifest::Pipeline};
use std::cmp::Reverse;

pub(super) fn order(pipeline: &Pipeline) -> Vec<usize> {
    let mut remaining: Vec<_> = pipeline
        .recipes
        .iter()
        .map(|r| r.estimate_ms.or(r.observed_ms).unwrap_or(100))
        .collect();
    let mut downstream = vec![0; remaining.len()];
    for (i, parents) in pipeline.deps.iter().enumerate().rev() {
        remaining[i] += downstream[i];
        for &parent in parents {
            downstream[parent] = downstream[parent].max(remaining[i]);
        }
    }
    let mut order: Vec<_> = (0..remaining.len()).collect();
    order.sort_by_key(|&i| Reverse(remaining[i]));
    if pipeline.recipes.iter().any(|r| r.target.waited) {
        // Every prerequisite has a strictly greater downstream cost
        // than its dependents. Adjacent steps with equal downstream cost
        // can trade places without crossing an edge or a fixed reservation.
        let eligible = |i: usize| pipeline.recipes[i].target.can_wait(&pipeline.plan.steps[i]);
        for group in order
            .chunk_by_mut(|&i, &j| downstream[i] == downstream[j] && eligible(i) && eligible(j))
        {
            group.sort_by_key(|&i| !pipeline.recipes[i].target.waited);
        }
    }
    order
}

/// Compiler thread counts are fixed at launch. Starting a tiny, independent
/// check beside a large compile can strand a core when the check exits. Only
/// defer a suffix of costed leaf checks with no CPU, dependency or lock claims.
pub(super) fn threads(p: &Pipeline, order: &[usize]) -> ThreadPlan {
    let targets = p
        .recipes
        .iter()
        .map(|r| {
            let mut target = r.target.clone();
            target.expected_ms = r.estimate_ms.or(r.observed_ms);
            target
        })
        .collect();
    let mut policy = ThreadPlan {
        targets,
        early: None,
    };
    if !p.recipes.iter().any(|r| r.elastic) {
        return policy;
    }
    let mut eligible = vec![true; order.len()];
    for &parent in p.deps.iter().flatten() {
        eligible[parent] = false;
    }
    let mut first = None;
    let mut total = 0;
    for &i in order.iter().rev() {
        let r = &p.recipes[i];
        let s = &p.plan.steps[i];
        let Some(cost) = r.estimate_ms.or(r.observed_ms) else {
            break;
        };
        if !eligible[i]
            || r.elastic
            || r.prepare.is_some()
            || !s.after.is_empty()
            || s.threads.is_some()
            || s.cpu_millicores.is_some()
            || s.exclusive.is_some()
        {
            break;
        }
        first = Some(i);
        total += cost;
    }
    if let Some(at) = first {
        let early: Vec<_> = p
            .recipes
            .iter()
            .map(|r| {
                let cost = r.estimate_ms.or(r.observed_ms).unwrap_or_default();
                let mut target = r.target.clone();
                if !r.elastic || cost == 0 {
                    target.max = 1;
                    return target;
                }
                // Ideal gain from n to n+1 threads is cost / (n * (n+1)).
                // Require twice the time of the entire tail to allow for overhead.
                target.max = (1..target.max)
                    .find(|&n| cost <= 2 * total * (n * (n + 1)) as u64)
                    .unwrap_or(target.max);
                target
            })
            .collect();
        if early.iter().any(|t| t.max > 1) {
            policy.early = Some((at, early));
        }
    }
    policy
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run::Pool, system::Budget};
    use serde_json::json;
    use std::fs;

    fn allocation(
        steps: serde_json::Value,
        memory: u64,
        cpus: usize,
        tasks: u64,
    ) -> serde_json::Value {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join(".aos")).unwrap();
        let data = json!({"version":1,"steps":steps});
        fs::write(project.path().join(".aos/ci.json"), data.to_string()).unwrap();
        let p = Pipeline::load(project.path(), false).unwrap();
        let order = order(&p);
        let budget = Budget {
            cpu_millicores: cpus * 1000,
            command_parallelism: cpus,
            hinted_parallelism: cpus,
            task_slots: Some(tasks),
            command_memory_mib: Some(memory),
            ..Budget::local()
        };
        Pool::new(&p.plan, budget)
            .unwrap()
            .ordered_preview(&p.deps, &order, &threads(&p, &order))
            .unwrap()
    }

    #[test]
    fn known_waits_get_a_head_start_between_the_same_prerequisite_and_join() {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join(".aos")).unwrap();
        let data = json!({"version":1,"steps":[
            {"id":"start","argv":["true"],"threads":1,"estimate_ms":1},
            {"id":"cpu","argv":["true"],"after":["start"],"estimate_ms":700},
            {"id":"wait","argv":["true"],"after":["start"],"estimate_ms":300},
            {"id":"join","argv":["true"],"after":["cpu","wait"],"estimate_ms":1}
        ]});
        fs::write(project.path().join(".aos/ci.json"), data.to_string()).unwrap();
        let mut p = Pipeline::load(project.path(), false).unwrap();
        assert_eq!(order(&p), [0, 1, 2, 3]);
        p.recipes[2].target.waited = true;
        p.recipes[3].target.waited = true;
        assert_eq!(order(&p), [0, 2, 1, 3]);
    }

    #[test]
    fn known_groups_use_their_own_memory_estimate_and_respect_all_three_limits() {
        let mut step = json!({"id":"verify","threads":"auto","memory_mib":260,"scratch_mib":32,
            "suite":{"case_memory_mib":64,"adaptive":false,"fixture":{"path":"gold","max_mib":5},
                "cases":(0..6).map(|i|json!({"id":format!("s{i}"),"argv":["emit"],
                  "fixture_access":"expect_nul"})).collect::<Vec<_>>()}});
        // 32 scratch + 29 shared + 69 per group. The first two already
        // fit. An additional 8 MiB suffices to admit a third group.
        for (m, cpu, tasks, lanes, charged) in [
            (564, 2, 16, 2, 260),
            (260, 8, 16, 2, 260),
            (267, 3, 16, 2, 260),
            (268, 3, 16, 3, 268),
            (512, 8, 4, 4, 337),
            (512, 8, 16, 6, 475),
        ] {
            let plan = allocation(json!([step]), m, cpu, tasks);
            assert_eq!(plan["thread_plan"]["verify"], lanes);
            assert_eq!(plan["memory_plan_mib"]["verify"], charged);
        }
        // Only one reader needs the 5 MiB stream. Two ordinary groups
        // fit beside it, with both shared reservations still charged.
        for i in 1..6 {
            step["suite"]["cases"][i]["fixture_access"] = json!("none");
        }
        let mixed = allocation(json!([step]), 260, 3, 16);
        assert_eq!(mixed["thread_plan"]["verify"], 3);
        assert_eq!(mixed["memory_plan_mib"]["verify"], 260);
        step["suite"]["fixture"] = json!({"argv":["build-reference"],"max_mib":5});
        assert_eq!(
            allocation(json!([step]), 564, 2, 16)["thread_plan"]["verify"],
            1
        );
        step["suite"] = json!({"discover":["compile"],"case_memory_mib":1});
        assert_eq!(
            allocation(json!([step]), 564, 2, 16)["thread_plan"]["verify"],
            1
        );
    }

    #[test]
    fn a_large_compiler_can_leave_room_for_a_smaller_test_and_early_targets_stay_bounded() {
        let mut check = json!({"id":"test","suite":{"case_memory_mib":50,
            "cases":[{"id":"a","argv":["a"]},{"id":"b","argv":["b"]}]},
            "memory_mib":80,"estimate_ms":1000});
        let compiler =
            json!({"id":"cc","argv":["cc"],"threads":"auto","memory_mib":140,"estimate_ms":1600});
        let preview = allocation(json!([compiler, check]), 240, 3, 3);
        assert_eq!(preview["thread_plan"], json!({"cc":1,"test":2}));
        assert_eq!(preview["memory_plan_mib"], json!({"cc":140,"test":100}));
        let smaller = allocation(json!([compiler, check]), 239, 3, 3);
        assert_eq!(smaller["thread_plan"]["test"], 1);
        check["suite"]["max_parallelism"] = json!(1);
        let pinned = allocation(
            json!([check,{"id":"fmt","argv":["fmt"],"estimate_ms":1}]),
            4000,
            6,
            8,
        );
        assert_eq!(pinned["thread_plan"]["test"], 1);
        assert_eq!(pinned["waves"], json!([["test", "fmt"]]));
    }

    #[test]
    fn small_known_tail_can_wait_but_memory_and_explicit_claims_take_priority() {
        let simulate = |check: serde_json::Value, memory| {
            allocation(
                json!([
                    {"id":"compile","argv":["make"],"threads":"auto","estimate_ms":1000}, check
                ]),
                memory,
                2,
                40,
            )
        };
        let quick = json!({"id":"quick","argv":["true"],"estimate_ms":25});
        let fast = simulate(quick.clone(), 800);
        assert_eq!(fast["thread_plan"]["compile"], 2);
        assert_eq!(fast["waves"], json!([["compile"], ["quick"]]));
        assert_eq!(simulate(quick, 400)["thread_plan"]["compile"], 1);
        for fixed in [
            json!({"id":"check","argv":["true"]}),
            json!({"id":"check","argv":["true"],"estimate_ms":400}),
            json!({"id":"check","argv":["true"],"estimate_ms":10,"cpu_millicores":100}),
            json!({"id":"check","argv":["true"],"estimate_ms":10,"exclusive":"writer"}),
        ] {
            let planned = simulate(fixed, 800);
            assert_eq!(planned["thread_plan"]["compile"], 1);
            assert_eq!(planned["waves"], json!([["compile", "check"]]));
        }
    }
}
