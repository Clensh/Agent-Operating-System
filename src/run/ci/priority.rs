//! Longest downstream chain first. A positive duration keeps this order
//! topological, including when a prerequisite fails before it can launch.
use super::manifest::Pipeline;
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
