//! The CLI translates positional arguments to the same typed requests as MCP.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

fn spans(text: &str) -> Result<Vec<Value>> {
    text.split(',')
        .map(|item| {
            let (start, end) = item.split_once('-').unwrap_or((item, item));
            Ok(json!({"start":start.parse::<usize>()?,"end":end.parse::<usize>()?}))
        })
        .collect()
}

pub fn parse(
    command: &str,
    mut args: impl Iterator<Item = String>,
) -> Result<(&'static str, Value)> {
    let number = |s: String| s.parse::<usize>();
    let call = match command {
        "packages" => (
            "project_packages",
            json!({"directory":args.next(),"offset":args.next().map(number).transpose()?,"expected_inventory":args.next()}),
        ),
        "storage" => (
            "workspace_storage",
            json!({"directory":args.next(),"area":args.next()}),
        ),
        "test-plan" => ("verification_plan", json!({})),
        "map" => ("project_map", json!({})),
        "tree" => (
            "directory_tree",
            json!({"path":args.next(),"cursor":args.next()}),
        ),
        "compare" => ("git_compare", json!({"base":args.next(),"tip":args.next()})),
        "review" => ("git_review", json!({})),
        "find" => ("find_files", json!({"query":args.next()})),
        "grep" | "symbols" | "refs" => {
            let tool = match command {
                "grep" => "search_code",
                "symbols" => "find_symbols",
                _ => "find_references",
            };
            (
                tool,
                json!({"query":args.next(),"directory":args.next(),"cursor":args.next()}),
            )
        }
        "trace" => {
            let names = args
                .next()
                .context("expected comma-separated identifiers")?;
            (
                "trace_symbols",
                json!({
                    "symbols": names.split(',').collect::<Vec<_>>(),
                    "directory":args.next(), "cursor":args.next()
                }),
            )
        }
        "deps" => (
            "file_dependencies",
            json!({"path":args.next(),"expected_sha256":args.next()}),
        ),
        "impact" => (
            "change_impact",
            json!({"path":args.next(),"depth":args.next().map(number).transpose()?,"directory":args.next(),"expected_sha256":args.next()}),
        ),
        "context" => ("file_context", json!({"path":args.next()})),
        "outline" => (
            "file_outline",
            json!({"path":args.next(),
            "offset":args.next().map(|n|n.parse::<u64>()).transpose()?, "expected_sha256":args.next()}),
        ),
        "history" => ("git_history", json!({"path":args.next()})),
        "evidence" => ("verification_status", json!({})),
        "fingerprint" => ("git_fingerprint", json!({})),
        "git" => ("git_state", json!({})),
        "read" => {
            let path = args.next().context("expected a file path")?;
            let first = args
                .next()
                .map(|s| s.parse::<u64>())
                .transpose()?
                .unwrap_or(1);
            let mut params = json!({"path":path,"start":first});
            if let Some(hash) = args.next() {
                params["expected_sha256"] = json!(hash);
            }
            ("read_excerpt", params)
        }

        "duplicates" => (
            "find_duplicates",
            json!({"path":args.next(),"start":args.next().map(number).transpose()?,
            "end":args.next().map(number).transpose()?,"directory":args.next(),"cursor":args.next(),"expected_sha256":args.next()}),
        ),
        "lines" => {
            let path = args.next().context("expected a file path")?;
            let ranges = spans(&args.next().context("expected line ranges like 1-4,9")?)?;
            (
                "read_ranges",
                json!({"path":path,"ranges":ranges,"expected_sha256":args.next()}),
            )
        }
        "hunks" => (
            "git_hunks",
            json!({"path":args.next(),"scope":args.next(),
            "offset":args.next().map(number).transpose()?,"expected_patch":args.next()}),
        ),
        "blame" => (
            "git_line_history",
            json!({"path":args.next(),
            "start":args.next().map(number).transpose()?,"limit":args.next().map(number).transpose()?,
            "expected_sha256":args.next()}),
        ),
        _ => bail!("unknown command, try aos --help"),
    };
    ensure!(
        args.next().is_none(),
        "unexpected arguments, see aos --help"
    );
    Ok(call)
}
