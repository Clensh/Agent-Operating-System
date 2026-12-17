//! Match test leads to the same status observation used to fingerprint a
//! checkout. A lead is never evidence. Queue requests still recheck the digest.
use super::{
    Git, Index, context,
    dependencies::Analysis,
    files,
    packages::{Catalog, marker},
};
use crate::jobs::{CHECKS, ProjectChecks, Task};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

fn key(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let stem = stem.strip_prefix("test_").unwrap_or(stem);
    ["_test", ".test", ".spec", "Test"]
        .into_iter()
        .find_map(|s| stem.strip_suffix(s))
        .unwrap_or(stem)
}

fn npm_script(index: &Index) -> bool {
    index.contains("package.json")
        && files::read_text(&index.root, "package.json")
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .is_some_and(|v| {
                v["scripts"]["test"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
            })
}

impl Index {
    pub(crate) fn plan_with_graph(
        &self,
        root: &Path,
        limit: usize,
    ) -> Result<(Value, Option<Analysis<'_>>)> {
        ensure!(self.matches_root(root), "checkout changed");
        let mut paths = Vec::new();
        let mut removed = HashSet::new();
        let current = Git.observe(root, |name, present| {
            paths.push(name.to_owned());
            if !present {
                removed.insert(name.to_owned());
            }
        })?;
        let mut broad = current.sha256.is_none() || paths.is_empty() || !removed.is_empty();
        let mut extensions = BTreeSet::new();
        let mut packages = BTreeSet::new();
        let mut keys = HashSet::new();
        let catalog = Catalog::from_paths(&self.paths);
        let mut hints = vec![];
        let mut seen = HashSet::new();
        let mut candidate = |path: &str, reason: &str| {
            if !removed.contains(path)
                && let Ok(position) = self.paths.binary_search_by(|name| name.as_str().cmp(path))
                && seen.insert(position)
                && hints.len() < limit
            {
                hints.push(json!({"path":path,"reason":reason}));
            }
        };
        for path in &paths {
            let name = path.rsplit('/').next().unwrap_or(path);
            let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
            broad |= marker(name) || !CHECKS.iter().any(|c| c.task.includes(ext));
            extensions.insert(ext);
            if let Some(dir) = catalog.owner(path) {
                packages.insert(dir);
            }
            keys.insert(key(path));
            if context::test_path(path) && self.contains(path) {
                candidate(path, "changed test path");
            }
        }
        let mut analysis = Value::Null;
        let mut observed = None;
        if !paths.is_empty() {
            let graph = &observed.insert(self.analysis(".")?).graph;
            broad |= graph.truncated || graph.skipped > 0;
            graph.walk(paths.iter().map(String::as_str), 3, |hit| {
                if hit.test_candidate {
                    candidate(hit.path, "import chain");
                }
            });
            analysis = json!({"scanned":graph.scanned,"skipped":graph.skipped,"unresolved":graph.unresolved,"partial":graph.incomplete()});
            for file in &self.paths {
                if context::test_path(file) && keys.contains(key(file)) {
                    candidate(file, "matching name");
                }
            }
        }
        let project = ProjectChecks::new(root);
        let mut checks = vec![];
        for check in CHECKS.iter().filter(|c| project.detects(c)) {
            let related = extensions.iter().any(|ext| check.task.includes(ext));
            let blocked = match check.task {
                Task::TestRust
                    if !self.contains("Cargo.lock") || !root.join("Cargo.lock").is_file() =>
                {
                    Some("Missing Cargo.lock")
                }
                Task::TestNpm if !npm_script(self) => Some("No readable npm test script"),
                _ => None,
            };
            let name = check.name.trim_start_matches("test_");
            let argv = current
                .sha256
                .as_ref()
                .filter(|_| blocked.is_none())
                .map(|sha| json!(["aos", "check", name, "--expect", sha]));
            checks.push(json!({"runner":name,"related":related,"blocked":blocked,"argv":argv}));
        }
        checks.sort_by_key(|check| (!check["blocked"].is_null(), check["related"] != true));
        let shared = catalog.omitted > 0 || packages.iter().any(|p| *p != ".");
        broad |= shared
            || !checks
                .iter()
                .any(|c| c["related"] == true && c["blocked"].is_null());
        ensure!(self.matches_root(root), "checkout changed");
        Ok((
            json!({"current":current,"checks":checks,"test_candidates":hints,"removed":removed.len(),
            "omitted_tests":seen.len().saturating_sub(hints.len()),"packages":packages.iter().take(40).collect::<Vec<_>>(),
            "omitted_packages":packages.len().saturating_sub(40),"analysis":analysis,"review_full_suite":broad,
            "note":"No tests ran. Check root markers, nested packages and tool availability. Commands require a trusted project in the workstation queue. Match test evidence to the final checkout."}),
            observed,
        ))
    }
}
