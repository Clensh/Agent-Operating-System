//! Share file reads only when calls start in the same folder and at the
//! same file. Each still validates its own cursor against the full query.
use super::{Call, Destination, Page};
use crate::project::{Index, LineQuery};
use crate::tools::output::Output;
use std::collections::BTreeMap;

pub(super) fn combine<D: Destination>(
    index: &Index,
    root: &std::path::Path,
    calls: &[&Call],
    pages: &mut [Option<Page<D>>],
) -> usize {
    let mut impacts = BTreeMap::<_, Vec<_>>::new();
    let mut groups = BTreeMap::<_, Vec<(usize, LineQuery<'_>)>>::new();
    for (i, c) in calls.iter().enumerate() {
        if c.tool == "change_impact" {
            match crate::tools::query::impact(index, &c.arguments) {
                Ok((dir, target)) => impacts.entry(dir).or_default().push((i, target)),
                Err(error) => pages[i] = Some(Page::error(error)),
            }
            continue;
        }
        let Ok((dir, query)) = crate::tools::lines(&c.tool, &c.arguments) else {
            continue;
        };
        let file = query
            .cursor
            .and_then(|s| s.split_once(':'))
            .map_or("0", |(file, _)| file);
        groups.entry((dir, file)).or_default().push((i, query));
    }
    let mut saved = 0;
    for ((dir, _), group) in groups {
        if group.len() < 2 {
            continue;
        }
        let (indices, queries): (Vec<_>, Vec<_>) = group.into_iter().unzip();
        // Fall back to independent calls on invalid input. A malformed query
        // or a stale digest must not invalidate another call's result.
        let Ok(hits) = index.search_group(dir, &queries) else {
            continue;
        };
        saved += hits.len() - 1;
        for (i, hit) in indices.into_iter().zip(hits) {
            pages[i] = Some(Page::encode(hit).unwrap_or_else(Page::error));
        }
    }
    for (directory, requests) in impacts {
        // All targets have been verified against their own supplied hashes.
        // Re-read each at the end, even when its neighbors failed.
        // Observe Git before building the root graph. A clean checkout has
        // no plan graph, and a failed plan must not suppress valid impacts.
        let mut planned = None;
        if directory == "."
            && let Some(i) = calls.iter().position(|c| c.tool == "verification_plan")
        {
            let limit = crate::tools::query::page_size(&calls[i].arguments, 25);
            let plan = index
                .plan_with_graph(root, limit)
                .and_then(|(result, graph)| {
                    planned = graph;
                    Page::ready(result)
                });
            pages[i] = Some(plan.unwrap_or_else(Page::error));
        }
        let analysis = if let Some(graph) = planned {
            saved += 1;
            Ok(graph)
        } else {
            index.analysis(directory)
        };
        if analysis.is_ok() {
            saved += requests.len() - 1;
        }
        for (i, request) in requests {
            pages[i] = Some(match &analysis {
                Err(error) => Page::error(error),
                Ok(graph) => graph
                    .report(request)
                    .and_then(Page::ready)
                    .unwrap_or_else(Page::error),
            });
        }
    }
    saved
}
