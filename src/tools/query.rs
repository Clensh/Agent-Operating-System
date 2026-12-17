use super::output::Output;
use crate::project::{Git, Index, ScanQuery, Search, VersionControl};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

// Compare alternatives against a single observation. A budget belongs to
// this read request only and can never be passed to the command executor.
#[derive(Default)]
pub(super) struct Observation {
    full: Option<crate::system::Planning>,
    local: std::sync::OnceLock<crate::system::Budget>,
}

impl Observation {
    pub fn for_batch<'a>(root: &Path, mut tools: impl Iterator<Item = &'a str>) -> Self {
        let full = tools.any(|name| matches!(name, "host_resources" | "workspace_capabilities"));
        Self {
            full: full.then(|| crate::system::Planning::sample(root)),
            ..Default::default()
        }
    }

    pub fn budget(&self) -> crate::system::Budget {
        match self.full {
            Some(data) => data.local,
            None => *self.local.get_or_init(crate::system::Budget::local),
        }
    }

    fn host(&self, root: &Path) -> crate::system::Planning {
        self.full
            .unwrap_or_else(|| crate::system::Planning::sample(root))
    }
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    args.get(key)
        .filter(|v| !v.is_null())
        .map(|s| s.as_str().context("expected a string"))
        .transpose()
}

pub(super) fn page_size(args: &Value, default: u64) -> usize {
    args["limit"].as_u64().unwrap_or(default).clamp(1, 80) as usize
}

pub(super) fn impact<'a>(
    index: &Index,
    args: &'a Value,
) -> Result<(&'a str, crate::project::Impact<'a>)> {
    let path = args["path"].as_str().context("path is required")?;
    let directory = optional_str(args, "directory")?.unwrap_or(".");
    let depth = args["depth"].as_u64().unwrap_or(2).try_into()?;
    let expected = optional_str(args, "expected_sha256")?;
    Ok((
        directory,
        index.prepare_impact(path, depth, page_size(args, 25), expected)?,
    ))
}

pub(super) fn scan<'a>(tool: &str, args: &'a Value) -> Result<(&'a str, ScanQuery<'a>)> {
    let optional = |key: &str| optional_str(args, key);
    if tool == "find_duplicates" {
        let selection =
            crate::project::Selection::deserialize(args).context("expected path, start and end")?;
        return Ok((
            selection.directory.unwrap_or("."),
            ScanQuery::Copies(selection, page_size(args, 25)),
        ));
    }
    if tool == "trace_symbols" {
        return Ok((
            optional("directory")?.unwrap_or("."),
            ScanQuery::Symbols {
                names: symbols(args)?,
                cursor: optional("cursor")?,
                limit: page_size(args, 12),
            },
        ));
    }
    let kind = match tool {
        "search_code" => Search::Literal,
        "find_symbols" => Search::Declaration,
        "find_references" => Search::Identifier,
        _ => bail!("not a text query"),
    };
    Ok((
        optional("directory")?.unwrap_or("."),
        ScanQuery::Lines(crate::project::LineQuery {
            kind,
            text: args["query"].as_str().context("query is required")?,
            cursor: optional("cursor")?,
            limit: page_size(args, 25),
        }),
    ))
}

fn symbols(args: &Value) -> Result<Vec<&str>> {
    args["symbols"]
        .as_array()
        .context("expected symbols")?
        .iter()
        .map(|name| name.as_str().context("expected a symbol name"))
        .collect()
}

/// A batch shares its inventory. Compatible searches also share a scan.
pub(super) fn query<'a, R: Output>(
    root: &Path,
    observation: &Observation,
    name: &str,
    args: &Value,
    snapshot: impl FnOnce() -> Result<&'a Index>,
) -> Result<R> {
    let limit = page_size(args, 25);
    let query = || args["query"].as_str().context("query is required");

    let optional = |key: &str| optional_str(args, key);
    R::ready(match name {
        "ci_plan" => {
            let base = optional("base")?;
            let worker = crate::system::Paths::from_env()
                .run
                .join("wakeup.sock")
                .exists();
            match args.get("preflight") {
                None | Some(Value::Bool(false)) => crate::run::ci::preview(root, base, worker)?,
                Some(Value::Bool(true)) if base.is_none() => {
                    crate::run::ci::preflight(root, worker)
                }
                Some(Value::Bool(true)) => bail!("preflight only supports a full pipeline"),
                _ => bail!("preflight must be a boolean"),
            }
        }
        "plan_commands" => crate::run::preview(root, args, || observation.budget())?,
        "preview_edits" => crate::project::patch(root, args.clone(), false)?,
        "workspace_capabilities" => observation.host(root).capabilities(root),
        "host_resources" => observation.host(root).resources(),
        "file_outline" => snapshot()?.outline(
            args["path"].as_str().context("path is required")?,
            args["offset"].as_u64().unwrap_or(0).try_into()?,
            limit,
            optional("expected_sha256")?,
        )?,
        "workspace_storage" => {
            snapshot()?.storage(optional("directory")?.unwrap_or("."), optional("area")?)?
        }
        "project_map" => return R::encode(snapshot()?.summary()),
        "verification_plan" => snapshot()?.plan_with_graph(root, limit)?.0,
        "project_packages" => snapshot()?.packages(
            optional("directory")?.unwrap_or("."),
            args["offset"].as_u64().unwrap_or(0).try_into()?,
            limit,
            optional("expected_inventory")?,
        )?,
        "directory_tree" => {
            return R::encode(snapshot()?.tree(
                args["path"].as_str().unwrap_or("."),
                args["cursor"].as_str(),
                limit,
            )?);
        }
        "find_files" => return R::encode(snapshot()?.find(query()?, limit)?),
        "search_code" | "find_symbols" | "find_references" | "trace_symbols"
        | "find_duplicates" => {
            let (dir, request) = scan(name, args)?;
            let index = snapshot()?;
            return match request {
                ScanQuery::Lines(q) => {
                    R::encode(index.search(q.kind, q.text, dir, q.cursor, q.limit)?)
                }
                ScanQuery::Symbols {
                    names,
                    cursor,
                    limit,
                } => R::encode(index.trace(&names, dir, cursor, limit)?),
                ScanQuery::Copies(selection, limit) => {
                    R::encode(index.duplicates(selection, limit)?)
                }
            };
        }
        "file_dependencies" => snapshot()?.dependencies(
            args["path"].as_str().context("path is required")?,
            optional("expected_sha256")?,
            limit,
        )?,
        "change_impact" => {
            let index = snapshot()?;
            let (directory, target) = impact(index, args)?;
            index.analysis(directory)?.report(target)?
        }
        "file_context" => {
            return R::encode(
                snapshot()?.context(args["path"].as_str().context("path is required")?)?,
            );
        }
        "read_ranges" => snapshot()?.ranges(
            args["path"].as_str().context("path is required")?,
            serde_json::from_value(args["ranges"].clone())
                .context("expected line ranges with start and optional end")?,
            optional("expected_sha256")?,
        )?,
        "git_line_history" => snapshot()?.line_history(
            root,
            args["path"].as_str().context("path is required")?,
            args["start"].as_u64().unwrap_or(1).try_into()?,
            limit,
            optional("expected_sha256")?,
        )?,
        "git_hunks" => Git::hunks(
            root,
            args["path"].as_str().context("path is required")?,
            optional("scope")?.unwrap_or("unstaged"),
            args["offset"].as_u64().unwrap_or(0).try_into()?,
            limit,
            optional("expected_patch")?,
        )?,
        "git_compare" => Git::compare(
            root,
            args["base"].as_str().context("base is required")?,
            optional("tip")?.unwrap_or("HEAD"),
            limit,
        )?,
        "git_history" => return R::encode(Git.history(root, args["path"].as_str(), limit)?),
        "git_review" => return R::encode(Git.review(root, limit)?),
        "read_excerpt" => {
            let path = args["path"].as_str().context("path is required")?;
            let start = args["start"].as_u64().unwrap_or(1).clamp(1, 1_000_000) as usize;
            let expected = match args.get("expected_sha256") {
                Some(value) => Some(value.as_str().context("expected_sha256 must be a string")?),
                None => None,
            };
            return R::encode(snapshot()?.page(path, start, limit, expected)?);
        }
        "build_diagnostics" => match (optional("job_id")?, optional("log")?) {
            (Some(id), None) => crate::jobs::diagnostics(root, snapshot()?, id, limit)?,
            (None, Some(log)) => snapshot()?.diagnostics(root, log, limit)?,
            _ => bail!("supply exactly one of job_id or log"),
        },
        "verification_status" => crate::jobs::evidence(&crate::system::Paths::from_env(), root)?,
        "git_fingerprint" => return R::encode(Git.fingerprint(root)?),
        "git_state" => return R::encode(Git.changes(root)?),
        _ => bail!("unknown tool"),
    })
}
