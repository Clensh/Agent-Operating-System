//! One inventory lookup per batch. Bound fan-out and response size even when
//! several tool calls would each fill a context window.
use super::{Toolset, query};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::thread;

pub(super) const MAX_CALLS: usize = 16;
const PAGE_BYTES: usize = 48 * 1024;
const BATCH_BYTES: usize = 128 * 1024;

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

impl Toolset {
    pub(super) fn batch(&mut self, args: &Value) -> Result<Value> {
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
        let index = calls
            .iter()
            .any(|c| {
                matches!(
                    c.tool.as_str(),
                    "project_map"
                        | "file_outline"
                        | "directory_tree"
                        | "find_files"
                        | "search_code"
                        | "find_symbols"
                        | "find_references"
                        | "trace_symbols"
                        | "file_context"
                        | "read_excerpt"
                )
            })
            .then(|| self.snapshot(refresh).map_err(|e| e.to_string()));
        let read = |call: &Call| {
            let result = query(&root, &call.tool, &call.arguments, || match &index {
                Some(Ok(i)) => Ok(*i),
                Some(Err(e)) => bail!("{e}"),
                None => bail!("inventory unavailable"),
            });
            match result {
                Ok(data) if data.to_string().len() <= PAGE_BYTES => json!({"result":data}),
                Ok(_) => {
                    json!({"error":"Result too large. Reduce the limit or call this tool separately."})
                }
                Err(e) => json!({"error":e.to_string()}),
            }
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
        let parallel = thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(4);
        let mut pages = Vec::with_capacity(unique.len());
        for group in unique.chunks(parallel) {
            if group.len() == 1
                || group.iter().all(|c| {
                    matches!(
                        c.tool.as_str(),
                        "project_map" | "directory_tree" | "read_excerpt" | "find_files"
                    )
                })
            {
                pages.extend(group.iter().map(|call| read(call)));
                continue;
            }
            thread::scope(|scope| {
                let mut tasks = Vec::new();
                for &call in &group[1..] {
                    tasks.push(thread::Builder::new().spawn_scoped(scope, move || read(call)));
                }
                pages.push(read(group[0]));
                for (task, call) in tasks.into_iter().zip(&group[1..]) {
                    pages.push(match task {
                        Ok(handle) => handle
                            .join()
                            .unwrap_or_else(|_| json!({"error":"Read interrupted"})),
                        Err(_) => read(call),
                    });
                }
            });
        }
        let mut bytes = BATCH_BYTES;
        let mut results = Vec::new();
        for pos in order {
            let page = &pages[pos];
            match bytes.checked_sub(page.to_string().len()) {
                Some(remaining) => {
                    bytes = remaining;
                    results.push(page.clone());
                }
                None => results.push(
                    json!({"error":"Batch response budget reached. Request this item separately."}),
                ),
            }
        }
        Ok(json!({"results":results, "unique_calls":unique.len()}))
    }
}
