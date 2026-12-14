use super::{Git, VersionControl, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, path::Path, time::Instant};

const MAX_PATHS: usize = 250_000;
const ENTRIES: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "Makefile",
    "Dockerfile",
    "README.md",
    "main.rs",
    "main.py",
    "main.go",
    "index.ts",
    "index.html",
];

#[derive(Debug, Serialize)]
pub struct ProjectMap {
    pub files: usize,
    pub directories: Vec<(String, usize)>,
    pub extensions: Vec<(String, usize)>,
    pub entrypoints: Vec<String>,
    pub excluded: usize,
    pub truncated: bool,
    pub build_ms: f64,
}

pub struct Index {
    pub(crate) root: File,
    pub(crate) paths: Vec<String>,
    pub(super) names: super::names::Names,
    pub(crate) map: ProjectMap,
    pub built: Instant,
}

fn top(counts: BTreeMap<&str, usize>, cap: usize) -> Vec<(String, usize)> {
    let mut items: Vec<_> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    items.truncate(cap);
    items.into_iter().map(|(k, n)| (k.to_owned(), n)).collect()
}

impl Index {
    pub fn load(root: &Path) -> Result<Self> {
        Self::from_backend(root, &Git)
    }
    pub fn from_backend(root: &Path, vcs: &dyn VersionControl) -> Result<Self> {
        let start = Instant::now();
        let dir = files::directory(root)?;
        let bytes = vcs.inventory(root)?;
        ensure!(
            bytes.len() <= 32 * 1024 * 1024,
            "inventory exceeds memory budget"
        );
        let mut paths = Vec::new();
        let mut excluded = 0;
        for raw in bytes.split(|&v| v == 0).filter(|v| !v.is_empty()) {
            if let Ok(path) = std::str::from_utf8(raw)
                && files::visible_path(path)
            {
                paths.push(path.to_owned());
            } else {
                excluded += 1;
            }
            ensure!(
                paths.len() <= MAX_PATHS,
                "project exceeds index budget, narrow the root"
            );
        }
        paths.sort_unstable();
        paths.dedup();
        let mut dirs = BTreeMap::new();
        let mut exts = BTreeMap::new();
        let mut entries = Vec::new();
        for path in &paths {
            let folder = path.split_once('/').map_or(".", |p| p.0);
            *dirs.entry(folder).or_default() += 1;
            let name = path.rsplit('/').next().unwrap();
            let ext = name
                .rsplit_once('.')
                .map(|p| p.1)
                .filter(|e| e.len() <= 16)
                .unwrap_or("other");
            *exts.entry(ext).or_default() += 1;
            if ENTRIES.contains(&name) {
                entries.push(path.clone());
            }
        }
        entries.sort_by_key(|s| (s.matches('/').count(), s.len()));
        let truncated = entries.len() > 32 || dirs.len() > 48 || exts.len() > 16;
        entries.truncate(32);
        let names = super::names::Names::new(&paths);
        let map = ProjectMap {
            files: paths.len(),
            directories: top(dirs, 48),
            extensions: top(exts, 16),
            entrypoints: entries,
            excluded,
            truncated,
            build_ms: start.elapsed().as_secs_f64() * 1000.,
        };
        Ok(Self {
            root: dir,
            paths,
            names,
            map,
            built: Instant::now(),
        })
    }
    pub fn summary(&self) -> &ProjectMap {
        &self.map
    }
    pub fn excerpt(&self, path: &str, first: usize, count: usize) -> Result<Vec<String>> {
        self.checked_excerpt(path, first, count, None)
    }

    pub fn checked_excerpt(
        &self,
        path: &str,
        first: usize,
        count: usize,
        expected: Option<&str>,
    ) -> Result<Vec<String>> {
        ensure!(self.contains(path), "file is not in project inventory");
        let text = files::read_text(&self.root, path)?;
        if let Some(expected) = expected {
            ensure!(
                format!("{:x}", Sha256::digest(text.as_bytes())) == expected,
                "file changed, refresh file_context before editing"
            );
        }
        Ok(text
            .lines()
            .skip(first.saturating_sub(1))
            .take(count.clamp(1, 100))
            .map(|s| s.chars().take(400).collect())
            .collect())
    }
}
