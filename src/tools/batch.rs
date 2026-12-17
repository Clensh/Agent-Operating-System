//! One inventory lookup per batch. Bound fan-out and response size even when
//! several tool calls would each fill a context window.
use super::{
    Need, Toolset,
    catalog::{self, Work},
    need,
    output::Destination,
    query,
};
mod reply;
mod search;
use crate::project::{Index, with_read_limit};
use anyhow::{Result, bail, ensure};
use reply::{Page, finish};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

pub(super) const MAX_CALLS: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    calls: Vec<Call>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Call {
    tool: String,
    #[serde(default = "empty")]
    arguments: Value,
}
fn empty() -> Value {
    json!({})
}

fn work(tool: &str) -> Work {
    catalog::lookup(tool).map_or(Work::Normal, |t| t.work)
}

impl Toolset {
    pub(super) fn batch<R: Destination>(&mut self, args: &Value) -> Result<R> {
        let Batch { calls, refresh } = Batch::deserialize(args)?;
        ensure!(
            (1..=MAX_CALLS).contains(&calls.len()),
            "expected 1–{MAX_CALLS} calls"
        );
        for call in &calls {
            ensure!(call.tool != "batch", "nested batches are unsupported");
            ensure!(
                call.tool.len() <= 64 && call.arguments.is_object(),
                "invalid tool call"
            );
        }
        let root = self.root.clone();
        let refresh = refresh || calls.iter().any(|c| c.arguments["refresh"] == true);
        let scope = calls
            .iter()
            .map(|c| need(&c.tool))
            .max()
            .unwrap_or(Need::Standalone);
        let paths: Vec<_> = calls
            .iter()
            .filter(|c| need(&c.tool) == Need::Files)
            .filter_map(|c| c.arguments["path"].as_str())
            .collect();
        let index = (scope != Need::Standalone).then(|| {
            self.snapshot(refresh, (scope == Need::Files).then_some(paths.as_slice()))
                .map_err(|e| e.to_string())
        });
        // A monorepo may exceed the inventory cap. Group literal lookups
        // separately in that case, without exposing a partial project map.
        let scoped = (scope == Need::Project && matches!(index, Some(Err(_))) && !paths.is_empty())
            .then(|| Index::for_files(&root, &paths));
        let observation =
            query::Observation::for_batch(&root, calls.iter().map(|c| c.tool.as_str()));
        let read = |call: &Call| {
            let result = query(&root, &observation, &call.tool, &call.arguments, || {
                if need(&call.tool) == Need::Files
                    && let Some(files) = &scoped
                {
                    return files.as_ref().map_err(|err| anyhow::anyhow!("{err}"));
                }
                match &index {
                    Some(Ok(i)) => Ok(*i),
                    Some(Err(e)) => bail!("{e}"),
                    None => bail!("inventory unavailable"),
                }
            });
            Some(result.unwrap_or_else(Page::error))
        };
        // Coalesce identical requests. Repeated calls report the very same observation.
        let mut unique = Vec::<&Call>::new();
        let mut order = Vec::new();
        for call in &calls {
            let pos = unique
                .iter()
                .position(|&old| call == old)
                .unwrap_or_else(|| {
                    unique.push(call);
                    unique.len() - 1
                });
            order.push(pos);
        }
        let mut pages: Vec<Option<Page<R>>> = (0..unique.len()).map(|_| None).collect();
        let mut others = Vec::new();
        let mut scans = Vec::new();
        for (i, c) in unique.iter().enumerate() {
            if work(&c.tool) == Work::Scan {
                scans.push(i)
            } else {
                others.push(i)
            }
        }
        let scan = || {
            let saved = match index.as_ref() {
                Some(Ok(i)) if scans.len() > 1 => search::combine(i, &root, &unique, &mut pages),
                _ => 0,
            };
            for &i in &scans {
                if pages[i].is_none() {
                    pages[i] = read(unique[i]);
                }
            }
            saved
        };

        // One scan owner. Other lanes draw independent reads from one queue,
        // with nested Git and project helpers limited to the assigned share.
        let concurrent = unique.len() > 1
            && others
                .iter()
                .any(|&i| work(&unique[i].tool) == Work::Normal);
        let width = if concurrent {
            let live = observation.budget();
            live.read_parallelism.min(live.command_parallelism)
        } else {
            1
        };
        let helpers = if scans.is_empty() {
            width.min(others.len()).saturating_sub(1)
        } else {
            width.saturating_sub(1).min(1)
        };
        if helpers == 0 {
            // A live cap of one also rules out nested Git and reader workers.
            // A single call or scan-only batch may still use all its own lanes.
            let cap = if concurrent { 1 } else { usize::MAX };
            let saved = with_read_limit(cap, scan);
            return with_read_limit(cap, || {
                for i in others {
                    pages[i] = read(unique[i]);
                }
                finish(&pages, &order, saved)
            });
        }
        let next = AtomicUsize::new(0);
        let work = || {
            let mut replies = Vec::new();
            while let Some(&i) = others.get(next.fetch_add(1, Ordering::Relaxed)) {
                replies.push((i, read(unique[i])));
            }
            replies
        };
        let (shared, replies) = thread::scope(|scope| {
            let mut handles = Vec::with_capacity(helpers);
            for _ in 0..helpers {
                if let Ok(h) =
                    thread::Builder::new().spawn_scoped(scope, || with_read_limit(1, work))
                {
                    handles.push(h);
                }
            }
            let slots = width - handles.len();
            let saved = with_read_limit(slots, scan);
            let mut replies = with_read_limit(slots, work);
            for worker in handles {
                if let Ok(rows) = worker.join() {
                    replies.extend(rows)
                }
            }
            (saved, replies)
        });
        for (i, page) in replies {
            pages[i] = page;
        }
        for i in others {
            pages[i].get_or_insert_with(|| Page::error("Read interrupted"));
        }
        finish(&pages, &order, shared)
    }
}
