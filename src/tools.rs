//! Small, read-only tools shared between stdio MCP and the command line.
mod schema;
use crate::project::watch::Monitor;
use crate::project::{Git, Index, Search, VersionControl};
use anyhow::{Context, Result, bail};
pub use schema::definitions;
use serde_json::{Value, json};
use std::path::PathBuf;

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
        let default = if name == "trace_symbols" { 12 } else { 25 };
        let limit = args["limit"].as_u64().unwrap_or(default).clamp(1, 80) as usize;
        let query = || args["query"].as_str().context("query is required");
        let refresh = args["refresh"].as_bool().unwrap_or(false);
        let optional = |key: &str| {
            args.get(key)
                .filter(|v| !v.is_null())
                .map(|value| value.as_str().context("expected a string"))
                .transpose()
        };
        Ok(match name {
            "project_map" => json!(self.snapshot(refresh)?.summary()),
            "directory_tree" => json!(self.snapshot(refresh)?.tree(
                args["path"].as_str().unwrap_or("."),
                args["cursor"].as_str(),
                limit
            )?),
            "find_files" => json!(self.snapshot(refresh)?.find(query()?, limit)?),
            "search_code" | "find_symbols" | "find_references" => {
                let kind = match name {
                    "search_code" => Search::Literal,
                    "find_symbols" => Search::Declaration,
                    _ => Search::Identifier,
                };
                json!(self.snapshot(refresh)?.search(
                    kind,
                    query()?,
                    optional("directory")?.unwrap_or("."),
                    optional("cursor")?,
                    limit
                )?)
            }
            "trace_symbols" => {
                let names = args["symbols"]
                    .as_array()
                    .context("expected symbols")?
                    .iter()
                    .map(|name| name.as_str().context("expected a symbol name"))
                    .collect::<Result<Vec<_>>>()?;
                json!(self.snapshot(refresh)?.trace(
                    &names,
                    optional("directory")?.unwrap_or("."),
                    optional("cursor")?,
                    limit
                )?)
            }
            "file_context" => json!(
                self.snapshot(refresh)?
                    .context(args["path"].as_str().context("path is required")?)?
            ),
            "git_history" => json!(Git.history(&self.root, args["path"].as_str(), limit)?),
            "git_review" => json!(Git.review(&self.root, limit)?),
            "read_excerpt" => {
                let path = args["path"].as_str().context("path is required")?;
                let start = args["start"].as_u64().unwrap_or(1).clamp(1, 1_000_000) as usize;
                let expected = match args.get("expected_sha256") {
                    Some(value) => {
                        Some(value.as_str().context("expected_sha256 must be a string")?)
                    }
                    None => None,
                };
                json!(self.snapshot(refresh)?.page(path, start, limit, expected)?)
            }
            "verification_status" => {
                crate::jobs::evidence(&crate::system::Paths::from_env(), &self.root)?
            }
            "git_fingerprint" => json!(Git.fingerprint(&self.root)?),
            "git_state" => json!(Git.changes(&self.root)?),
            _ => bail!("unknown tool"),
        })
    }
}
