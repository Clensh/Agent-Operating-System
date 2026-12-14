//! Small, read-only tools shared between stdio MCP and the command line.
mod batch;
mod catalog;
use catalog::Need;
mod output;
mod query;
mod schema;
use crate::project::Index;
use crate::project::watch::Monitor;
use anyhow::{Context, Result};
use query::{lines, query};
pub use schema::{definition, definitions};
use serde_json::Value;
use std::path::PathBuf;

pub fn descriptions() -> impl Iterator<Item = (&'static str, &'static str)> {
    catalog::TOOLS.iter().map(|t| (t.name, t.description))
}

fn need(tool: &str) -> Need {
    catalog::lookup(tool).map_or(Need::Standalone, |t| t.need)
}

#[derive(Default)]
pub struct Toolset {
    root: PathBuf,
    index: Option<Index>,
    files_only: bool,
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

    // A cold reader can open a known file even if the full inventory does
    // not fit. Keep a narrow inventory for paging only. Never let a project
    // query or a new literal path mistake it for the complete checkout.
    fn snapshot(&mut self, refresh: bool, paths: Option<&[&str]>) -> Result<&Index> {
        let reusable = !refresh
            && self.persistent
            && self.index.as_ref().is_some_and(|index| {
                (!self.files_only
                    || paths.is_some_and(|names| names.iter().all(|p| index.contains(p))))
                    && index.matches_root(&self.root)
                    && self.monitor.fresh(index)
            });
        if !reusable {
            self.monitor = Monitor::default();
            self.index = None;
            let index = match paths {
                Some([one]) => Index::for_file(&self.root, one)?,
                Some(names) => Index::for_files(&self.root, names)?,
                None => Index::load(&self.root)?,
            };
            if self.persistent {
                self.monitor = Monitor::start(&index);
            }
            self.files_only = paths.is_some();
            self.index = Some(index);
        }
        Ok(self.index.as_ref().expect("inventory just refreshed"))
    }

    pub fn call(&mut self, name: &str, args: &Value) -> Result<Value> {
        self.invoke(name, args)
    }

    pub(crate) fn call_text(&mut self, name: &str, args: &Value) -> Result<String> {
        self.invoke(name, args)
    }

    fn invoke<R: output::Destination>(&mut self, name: &str, args: &Value) -> Result<R> {
        if name == "batch" {
            return self.batch(args);
        }
        let refresh = args["refresh"].as_bool().unwrap_or(false);
        let root = self.root.clone();
        let selected = if need(name) == Need::Files {
            Some([args["path"].as_str().context("path is required")?])
        } else {
            None
        };
        query(&root, name, args, || {
            self.snapshot(refresh, selected.as_ref().map(|one| one.as_slice()))
        })
    }
}
