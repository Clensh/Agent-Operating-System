//! Share file reads only when calls start in the same folder and at the
//! same file. Each still validates its own cursor against the full query.
use super::{Call, Destination, Page};
use crate::project::{Index, LineQuery};
use crate::tools::output::Output;
use std::collections::BTreeMap;

pub(super) fn combine<D: Destination>(
    index: &Index,
    calls: &[&Call],
    pages: &mut [Option<Page<D>>],
) -> usize {
    let mut groups = BTreeMap::<_, Vec<(usize, LineQuery<'_>)>>::new();
    for (i, c) in calls.iter().enumerate() {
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
    saved
}
