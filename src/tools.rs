//! Small, read-only tools shared between stdio MCP and the command line.
mod batch;
mod schema;
use crate::project::watch::Monitor;
use crate::project::{Git, Index, Search, VersionControl};
use anyhow::{Context, Result, bail};
pub use schema::definitions;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Need {
    None,
    Files,
    Project,
}

fn need(tool: &str) -> Need {
    match tool {
        "read_excerpt" | "read_ranges" | "file_outline" | "git_line_history" => Need::Files,
        "project_map" | "directory_tree" | "find_files" | "search_code" | "find_symbols"
        | "find_references" | "trace_symbols" | "file_context" | "file_dependencies"
        | "change_impact" | "verification_plan" | "project_packages" => Need::Project,
        _ => Need::None,
    }
}

#[derive(Default)]
pub struct Toolset {
    root: PathBuf,
    index: Option<Index>,
    monitor: Monitor,
    persistent: bool,
}

impl Toolset {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            persistent: true,
            ..Self::default()
        }
    }

    pub fn once(root: PathBuf) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    pub(crate) fn release_expired(&mut self) -> Option<std::time::Duration> {
        let elapsed = self.index.as_ref()?.built.elapsed();
        let remaining = self.monitor.lifetime().saturating_sub(elapsed);
        if remaining.is_zero() {
            self.monitor = Monitor::default();
            self.index = None;
            return None;
        }
        Some(remaining)
    }

    fn snapshot(&mut self, refresh: bool) -> Result<&Index> {
        if refresh
            || !self
                .index
                .as_ref()
                .is_some_and(|x| x.matches_root(&self.root) && self.monitor.fresh(x))
        {
            self.index = None;
            self.monitor = Monitor::default();
            let index = Index::load(&self.root)?;
            if self.persistent {
                self.monitor = Monitor::start(&index);
            }
            self.index = Some(index);
        }
        Ok(self.index.as_ref().expect("inventory just refreshed"))
    }

    pub fn call(&mut self, name: &str, args: &Value) -> Result<Value> {
        if name == "batch" {
            return self.batch(args);
        }
        if !self.persistent && need(name) == Need::Files {
            let path = args["path"].as_str().context("path is required")?;
            let file = Index::for_file(&self.root, path)?;
            return query(&self.root, name, args, || Ok(&file));
        }
        let root = self.root.clone();
        let refresh = args["refresh"].as_bool().unwrap_or(false);
        query(&root, name, args, || self.snapshot(refresh))
    }
}

fn lines<'a>(tool: &str, args: &'a Value) -> Result<(&'a str, crate::project::LineQuery<'a>)> {
    let kind = match tool {
        "search_code" => Search::Literal,
        "find_symbols" => Search::Declaration,
        "find_references" => Search::Identifier,
        _ => bail!("not a text query"),
    };
    let optional = |key: &str| {
        args.get(key)
            .filter(|v| !v.is_null())
            .map(|s| s.as_str().context("expected a string"))
            .transpose()
    };
    Ok((
        optional("directory")?.unwrap_or("."),
        crate::project::LineQuery {
            kind,
            text: args["query"].as_str().context("query is required")?,
            cursor: optional("cursor")?,
            limit: args["limit"].as_u64().unwrap_or(25).clamp(1, 80) as usize,
        },
    ))
}

/// A batch shares its inventory. Compatible searches also share a scan.
fn query<'a>(
    root: &Path,
    name: &str,
    args: &Value,
    snapshot: impl FnOnce() -> Result<&'a Index>,
) -> Result<Value> {
    let default = if name == "trace_symbols" { 12 } else { 25 };
    let limit = args["limit"].as_u64().unwrap_or(default).clamp(1, 80) as usize;
    let query = || args["query"].as_str().context("query is required");

    let optional = |key: &str| {
        args.get(key)
            .filter(|v| !v.is_null())
            .map(|value| value.as_str().context("expected a string"))
            .transpose()
    };
    Ok(match name {
        "workspace_capabilities" => crate::system::capabilities(root),
        "host_resources" => crate::system::resources(root),
        "file_outline" => snapshot()?.outline(
            args["path"].as_str().context("path is required")?,
            args["offset"].as_u64().unwrap_or(0).try_into()?,
            limit,
            optional("expected_sha256")?,
        )?,
        "project_map" => json!(snapshot()?.summary()),
        "verification_plan" => snapshot()?.verification_plan(root, limit)?,
        "project_packages" => snapshot()?.packages(
            optional("directory")?.unwrap_or("."),
            args["offset"].as_u64().unwrap_or(0).try_into()?,
            limit,
            optional("expected_inventory")?,
        )?,
        "directory_tree" => json!(snapshot()?.tree(
            args["path"].as_str().unwrap_or("."),
            args["cursor"].as_str(),
            limit
        )?),
        "find_files" => json!(snapshot()?.find(query()?, limit)?),
        "search_code" | "find_symbols" | "find_references" => {
            let (dir, q) = lines(name, args)?;
            json!(snapshot()?.search(q.kind, q.text, dir, q.cursor, q.limit)?)
        }
        "trace_symbols" => {
            let names = args["symbols"]
                .as_array()
                .context("expected symbols")?
                .iter()
                .map(|name| name.as_str().context("expected a symbol name"))
                .collect::<Result<Vec<_>>>()?;
            json!(snapshot()?.trace(
                &names,
                optional("directory")?.unwrap_or("."),
                optional("cursor")?,
                limit
            )?)
        }
        "file_dependencies" => snapshot()?.dependencies(
            args["path"].as_str().context("path is required")?,
            optional("expected_sha256")?,
            limit,
        )?,
        "change_impact" => snapshot()?.impact(
            args["path"].as_str().context("path is required")?,
            optional("directory")?.unwrap_or("."),
            args["depth"].as_u64().unwrap_or(2).try_into()?,
            limit,
            optional("expected_sha256")?,
        )?,
        "file_context" => {
            json!(snapshot()?.context(args["path"].as_str().context("path is required")?)?)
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
        "git_history" => json!(Git.history(root, args["path"].as_str(), limit)?),
        "git_review" => json!(Git.review(root, limit)?),
        "read_excerpt" => {
            let path = args["path"].as_str().context("path is required")?;
            let start = args["start"].as_u64().unwrap_or(1).clamp(1, 1_000_000) as usize;
            let expected = match args.get("expected_sha256") {
                Some(value) => Some(value.as_str().context("expected_sha256 must be a string")?),
                None => None,
            };
            json!(snapshot()?.page(path, start, limit, expected)?)
        }
        "verification_status" => crate::jobs::evidence(&crate::system::Paths::from_env(), root)?,
        "git_fingerprint" => json!(Git.fingerprint(root)?),
        "git_state" => json!(Git.changes(root)?),
        _ => bail!("unknown tool"),
    })
}
