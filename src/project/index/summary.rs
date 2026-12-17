//! Rank paths from the sorted inventory. Keep only the leading directories
//! even when every file belongs to a different top-level folder.
use super::{Index, ProjectMap};
use crate::project::packages;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    time::Instant,
};

fn top<'a>(
    counts: impl IntoIterator<Item = (&'a str, usize)>,
    cap: usize,
    truncated: &mut bool,
) -> Vec<(String, usize)> {
    let mut heap = BinaryHeap::with_capacity(cap);
    for (name, count) in counts {
        let rank = (Reverse(count), name);
        if heap.len() < cap {
            heap.push(rank);
        } else {
            *truncated = true;
            if heap.peek().is_some_and(|worst| rank < *worst) {
                *heap.peek_mut().unwrap() = rank;
            }
        }
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|(Reverse(n), k)| (k.to_owned(), n))
        .collect()
}

// All paths with the same "name/" prefix are adjacent. Direct children
// of the root can appear anywhere in that order. Count them separately.
fn directories(mut paths: &[String]) -> impl Iterator<Item = (&str, usize)> {
    let mut root = 0;
    std::iter::from_fn(move || {
        while let Some((first, rest)) = paths.split_first() {
            paths = rest;
            let Some(slash) = memchr::memchr(b'/', first.as_bytes()) else {
                root += 1;
                continue;
            };
            let prefix = &first[..=slash];
            let mut adjacent = 0;
            while adjacent < 8 && paths.get(adjacent).is_some_and(|s| s.starts_with(prefix)) {
                adjacent += 1;
            }
            if adjacent == 8 {
                adjacent += paths[adjacent..].partition_point(|s| s.starts_with(prefix));
            }
            paths = &paths[adjacent..];
            return Some((&first[..slash], adjacent + 1));
        }
        (root > 0).then(|| (".", std::mem::take(&mut root)))
    })
}

impl Index {
    pub(super) fn build_map(&self) -> ProjectMap {
        let start = Instant::now();
        let mut truncated = false;
        let directories = top(directories(&self.paths), 48, &mut truncated);
        let mut exts = BTreeMap::new();
        let mut entries = BinaryHeap::with_capacity(33);
        let mut previous = None;
        let mut count = 0;
        for path in &self.paths {
            let name = path.rsplit('/').next().unwrap();
            let ext = name
                .rsplit_once('.')
                .map(|p| p.1)
                .filter(|e| e.len() <= 16)
                .unwrap_or("other");
            if previous != Some(ext) {
                if let Some(last) = previous.replace(ext) {
                    *exts.entry(last).or_default() += count;
                }
                count = 0;
            }
            count += 1;
            if matches!(
                name,
                "README.md" | "main.rs" | "main.py" | "main.go" | "index.ts" | "index.html"
            ) || packages::marker(name)
            {
                entries.push((
                    memchr::memchr_iter(b'/', path.as_bytes()).count(),
                    path.len(),
                    path,
                ));
                if entries.len() > 32 {
                    entries.pop();
                    truncated = true;
                }
            }
        }
        if let Some(last) = previous {
            *exts.entry(last).or_default() += count;
        }
        ProjectMap {
            files: self.paths.len(),
            directories,
            extensions: top(exts, 16, &mut truncated),
            entrypoints: entries
                .into_sorted_vec()
                .into_iter()
                .map(|(_, _, p)| p.clone())
                .collect(),
            excluded: self.excluded,
            truncated,
            build_ms: (self.inventory_time + start.elapsed()).as_secs_f64() * 1000.,
        }
    }
}
