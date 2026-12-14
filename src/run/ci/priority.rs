//! Longest downstream chain first. A positive duration keeps this order
//! topological, including when a prerequisite fails before it can launch.
use super::{
    super::admission::ThreadPlan,
    manifest::{MAX_LANES, Pipeline},
};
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
    order
}

/// Compiler thread counts are fixed at launch. Starting a tiny, independent
/// check beside a large compile can strand a core when the check exits. Only
/// defer a suffix of costed leaf checks with no CPU, dependency or lock claims.
pub(super) fn threads(p: &Pipeline, order: &[usize]) -> ThreadPlan {
    let targets: Vec<_> = p
        .recipes
        .iter()
        .map(|r| {
            if r.elastic {
                r.suite
                    .as_ref()
                    .and_then(|s| s.max_parallelism)
                    .unwrap_or(MAX_LANES)
            } else {
                1
            }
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
                if !r.elastic || cost == 0 {
                    return 1;
                }
                // Ideal gain from n to n+1 threads is cost / (n * (n+1)).
                // Require twice the time of the entire tail to allow for overhead.
                (1..MAX_LANES)
                    .find(|&n| cost <= 2 * total * (n * (n + 1)) as u64)
                    .unwrap_or(MAX_LANES)
            })
            .collect();
        if early.iter().any(|n| *n > 1) {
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

    #[test]
    fn small_known_tail_can_wait_but_memory_and_explicit_claims_take_priority() {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join(".aos")).unwrap();
        let simulate = |check: serde_json::Value, memory| {
            let pipeline = json!({"version":1,"steps":[
                {"id":"compile","argv":["make"],"threads":"auto","estimate_ms":1000},
                check
            ]});
            fs::write(project.path().join(".aos/ci.json"), pipeline.to_string()).unwrap();
            let p = Pipeline::load(project.path()).unwrap();
            let order = order(&p);
            let budget = Budget {
                cpu_millicores: 2000,
                command_parallelism: 2,
                hinted_parallelism: 2,
                task_slots: Some(40),
                command_memory_mib: Some(memory),
                ..Budget::local()
            };
            Pool::new(&p.plan, budget)
                .unwrap()
                .ordered_preview(&p.deps, &order, &threads(&p, &order))
                .unwrap()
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
