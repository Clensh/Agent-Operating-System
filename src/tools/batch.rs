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
use std::thread;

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
        let Batch { calls, refresh } = serde_json::from_value(args.clone())?;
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
        // Large scans parallelize their own file reads. Never multiply
        // their reader pools by the number of simultaneous tool calls.
        let scan = |&i: &usize| work(&unique[i].tool) == Work::Scan;
        let parallel =
            if remaining.len() <= 1 || remaining.iter().all(simple) || remaining.iter().any(scan) {
                1
            } else {
                crate::system::Budget::local().read_parallelism
            };
        for group in remaining.chunks(parallel) {
            if group.len() == 1 || group.iter().all(simple) {
                for &i in group {
                    pages[i] = read(unique[i]);
                }
                continue;
            }
            thread::scope(|scope| {
                let mut tasks = Vec::new();
                for &i in &group[1..] {
                    let call = unique[i];
                    tasks.push(thread::Builder::new().spawn_scoped(scope, move || read(call)));
                }
                pages[group[0]] = read(unique[group[0]]);
                for (task, &i) in tasks.into_iter().zip(&group[1..]) {
                    pages[i] = match task {
                        Ok(handle) => handle
                            .join()
                            .unwrap_or_else(|_| Some(Page::error("Read interrupted"))),
                        Err(_) => read(unique[i]),
                    };
                }
            });
        }
        finish(&pages, &order, shared)
    }
}
