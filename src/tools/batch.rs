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
use crate::project::Index;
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
        let read = |call: &Call| {
            let result = query(&root, &call.tool, &call.arguments, || {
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
        let shared = match index.as_ref() {
            Some(Ok(i)) if unique.len() > 1 => search::combine(i, &unique, &mut pages),
            _ => 0,
        };
        let remaining: Vec<_> = (0..pages.len()).filter(|&i| pages[i].is_none()).collect();
        let simple = |&i: &usize| work(&unique[i].tool) == Work::Inline;
        // Large scans parallelize their own file reads. Keep scans sequential
        // so reader pools never multiply, while running non-scan calls in parallel.
        let scan = |&i: &usize| work(&unique[i].tool) == Work::Scan;
        let (scans, others): (Vec<usize>, Vec<usize>) = remaining.into_iter().partition(scan);
        for i in scans {
            pages[i] = read(unique[i]);
        }
        let parallel = if others.len() <= 1 || others.iter().all(simple) {
            1
        } else {
            crate::system::Budget::local()
                .read_parallelism
                .min(others.len())
                .max(1)
        };
        if parallel == 1 {
            for i in others {
                pages[i] = read(unique[i]);
            }
        } else {
            let next = AtomicUsize::new(0);
            let slots: Vec<std::sync::Mutex<Option<Page<R>>>> = (0..others.len())
                .map(|_| std::sync::Mutex::new(None))
                .collect();
            let run_worker = || {
                loop {
                    let pos = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&idx) = others.get(pos) else { break };
                    let page = read(unique[idx]);
                    if let Ok(mut slot) = slots[pos].lock() {
                        *slot = page;
                    }
                }
            };
            thread::scope(|scope| {
                let mut handles = Vec::with_capacity(parallel - 1);
                for _ in 1..parallel {
                    handles.push(thread::Builder::new().spawn_scoped(scope, run_worker));
                }
                run_worker();
                for handle in handles.into_iter().flatten() {
                    let _ = handle.join();
                }
            });
            for (pos, &idx) in others.iter().enumerate() {
                pages[idx] = slots[pos]
                    .lock()
                    .ok()
                    .and_then(|mut s| s.take())
                    .or_else(|| Some(Page::error("Read interrupted")));
            }
        }
        finish(&pages, &order, shared)
    }
}
