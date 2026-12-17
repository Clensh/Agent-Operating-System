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
    recent: Vec<String>,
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
            self.recent.clear();
            return None;
        }
        Some(remaining)
    }

    // A new name alone is not evidence that the agent will return. Keep
    // names (never handles or contents) only as hints for the next Git
    // query. Each path is at most 4 KiB and there is at most one batch.
    fn revisit(&mut self, previous: Index, name: &str) -> Vec<String> {
        for path in previous.paths {
            if self.recent.len() == batch::MAX_CALLS {
                self.recent.remove(0);
            }
            self.recent.push(path);
        }
        if let Some(position) = self.recent.iter().position(|p| p == name) {
            self.recent.swap_remove(position);
            std::mem::take(&mut self.recent)
        } else {
            Vec::new()
        }
    }

    // A cold reader can open a known file even if the full inventory does
    // not fit. Keep a narrow inventory for paging only. Never let a project
    // query or a new literal path mistake it for the complete checkout.
    fn snapshot(&mut self, refresh: bool, paths: Option<&[&str]>) -> Result<&Index> {
        let fresh = self.index.as_ref().filter(|index| {
            !refresh
                && self.persistent
                && index.matches_root(&self.root)
                && self.monitor.fresh(index)
        });
        let reusable = fresh.is_some_and(|index| {
            !self.files_only || paths.is_some_and(|names| names.iter().all(|p| index.contains(p)))
        });
        let keep_names = fresh.is_some() && self.files_only;
        if !reusable {
            self.monitor = Monitor::default();
            let companions = match (self.index.take(), paths) {
                (Some(previous), Some([one])) if keep_names => self.revisit(previous, one),
                _ => {
                    self.recent.clear();
                    Vec::new()
                }
            };
            let mut index = match paths {
                Some([one]) => Index::for_page(&self.root, one, &companions),
                Some(names) => Index::for_files(&self.root, names),
                None => Index::load(&self.root),
            }
            .inspect_err(|_| self.recent.clear())?;
            if self.persistent {
                self.monitor = Monitor::start(&index);
                if paths.is_none() {
                    index.retain_parsed_imports();
                }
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
        query(&root, &query::Observation::default(), name, args, || {
            self.snapshot(refresh, selected.as_ref().map(|one| one.as_slice()))
        })
    }
}

#[test]
fn paging_rechecks_only_recent_literal_names_without_caching_contents() {
    use serde_json::json;
    use std::{fs, process::Command};

    let root = tempfile::tempdir().unwrap();
    assert!(
        Command::new("git")
            .current_dir(root.path())
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    for name in ["literal[1]", "another", "hidden", "new", "unused"] {
        fs::write(root.path().join(name), name).unwrap();
    }
    fs::write(root.path().join(".gitignore"), "hidden\n").unwrap();
    let mut tools = Toolset::new(root.path().to_owned());
    let read = |tools: &mut Toolset, name: &str| tools.call("read_excerpt", &json!({"path":name}));
    read(&mut tools, "literal[1]").unwrap();
    read(&mut tools, "another").unwrap();
    // Two different pages alone do not justify repeated wider inventories.
    assert_eq!(tools.index.as_ref().unwrap().paths, ["another"]);
    read(&mut tools, "literal[1]").unwrap();
    assert_eq!(
        tools.index.as_ref().unwrap().paths,
        ["another", "literal[1]"]
    );
    let built = tools.index.as_ref().unwrap().built;
    assert_eq!(read(&mut tools, "another").unwrap()["lines"][0], "another");
    assert_eq!(built, tools.index.as_ref().unwrap().built);
    fs::write(root.path().join("another"), "changed").unwrap();
    assert_eq!(read(&mut tools, "another").unwrap()["lines"][0], "changed");
    fs::write(root.path().join(".gitignore"), "hidden\nanother\n").unwrap();
    read(&mut tools, "new").unwrap();
    assert!(read(&mut tools, "another").is_err());
    assert!(read(&mut tools, "hidden").is_err());
    assert!(tools.index.is_none() && tools.recent.is_empty());
    read(&mut tools, "new").unwrap();
    tools
        .call("read_excerpt", &json!({"path":"literal[1]","refresh":true}))
        .unwrap();
    assert_eq!(tools.index.as_ref().unwrap().paths, ["literal[1]"]);
    assert_eq!(tools.call("project_map", &json!({})).unwrap()["files"], 4);
}
