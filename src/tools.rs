//! Small, read-only tools shared between stdio MCP and the command line.
mod batch;
mod query;
mod schema;
use crate::project::Index;
use crate::project::watch::Monitor;
use anyhow::{Context, Result};
use query::{lines, query};
pub use schema::definitions;
use serde_json::Value;
use std::path::PathBuf;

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
        | "find_duplicates" | "change_impact" | "verification_plan" | "project_packages"
        | "build_diagnostics" | "workspace_storage" => Need::Project,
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
