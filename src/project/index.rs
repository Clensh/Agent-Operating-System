use super::{Git, Inventory, VersionControl, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BinaryHeap},
    fs::File,
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

pub(super) const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "Makefile",
    "Dockerfile",
    "go.work",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle.kts",
    "CMakeLists.txt",
    "meson.build",
    "composer.json",
    "Gemfile",
    "Rakefile",
    "Package.swift",
    "build.zig",
    "mix.exs",
    "deno.json",
    "tsconfig.json",
    "requirements.txt",
    "setup.py",
    "global.json",
    "Directory.Build.props",
    "pubspec.yaml",
    "Cargo.lock",
    "pnpm-workspace.yaml",
    "dune-project",
];
const ENTRIES: &[&str] = &[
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
    names: OnceLock<super::names::Names>,
    map: OnceLock<ProjectMap>,
    signature: OnceLock<String>,
    excluded: usize,
    inventory_time: Duration,
    pub built: Instant,
}

fn top(counts: BTreeMap<&str, usize>, cap: usize) -> Vec<(String, usize)> {
    use std::cmp::Reverse;
    let mut top = BinaryHeap::with_capacity(cap + 1);
    for (name, count) in counts {
        top.push((Reverse(count), name));
        if top.len() > cap {
            top.pop();
        }
    }
    top.into_sorted_vec()
        .into_iter()
        .map(|(Reverse(n), k)| (k.to_owned(), n))
        .collect()
}

// A path can be replaced while a cached descriptor still references the
// renamed directory. Compare device and inode even without file watches.
fn same_directory(dir: &File, root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((dir.metadata(),root.symlink_metadata()),(Ok(a),Ok(b)) if b.is_dir() && a.dev()==b.dev() && a.ino()==b.ino())
}

impl Index {
    pub(crate) fn matches_root(&self, path: &Path) -> bool {
        same_directory(&self.root, path)
    }

    pub fn load(root: &Path) -> Result<Self> {
        Self::from_backend(root, &Git)
    }

    // Keep a scoped inventory local to a single-file operation. It must
    // never populate the project cache or drive a search for related paths.
    pub(crate) fn for_file(root: &Path, path: &str) -> Result<Self> {
        ensure!(files::visible_path(path), "path excluded");
        let index = Self::collect(root, |out| Git::list(root, Some(&[path]), out))?;
        ensure!(
            index.paths == [path],
            "file is not in the project inventory"
        );
        Ok(index)
    }

    pub(crate) fn for_files(root: &Path, paths: &[&str]) -> Result<Self> {
        let dir = files::directory(root)?;
        // An invalid directory argument must not expand the pathspec into
        // a whole tree and prevent unrelated valid batch items from succeeding.
        let mut files: Vec<_> = paths
            .iter()
            .copied()
            .filter(|path| {
                path.len() <= 4096
                    && files::open_relative(&dir, path, false)
                        .and_then(|f| Ok(f.metadata()?))
                        .is_ok_and(|m| m.is_file())
            })
            .collect();
        files.sort_unstable();
        files.dedup();
        Self::collect(root, |out| Git::list(root, Some(&files), out))
    }

    pub fn from_backend(root: &Path, vcs: &dyn VersionControl) -> Result<Self> {
        Self::collect(root, |out| vcs.inventory(root, out))
    }

    fn collect(root: &Path, list: impl FnOnce(&mut Inventory) -> Result<()>) -> Result<Self> {
        let start = Instant::now();
        let dir = files::directory(root)?;
        let mut inventory = Inventory::default();
        list(&mut inventory)?;
        ensure!(
            same_directory(&dir, root),
            "checkout replaced while mapping"
        );
        let Inventory {
            mut paths,
            excluded,
            ..
        } = inventory;
        paths.sort_unstable();
        paths.dedup();
        Ok(Self {
            root: dir,
            paths,
            names: OnceLock::new(),
            map: OnceLock::new(),
            signature: OnceLock::new(),
            excluded,
            inventory_time: start.elapsed(),
            built: Instant::now(),
        })
    }

    // A one-shot excerpt needs neither a map nor a full search buffer.
    // Concurrent MCP reads still build each derived view at most once.
    pub(super) fn names(&self) -> &super::names::Names {
        self.names
            .get_or_init(|| super::names::Names::new(&self.paths))
    }

    pub(super) fn signature(&self) -> &str {
        self.signature.get_or_init(|| {
            use sha2::{Digest, Sha256};
            let mut sha = Sha256::new();
            for path in &self.paths {
                sha.update(path.as_bytes());
                sha.update(b"\n");
            }
            format!("{:x}", sha.finalize())
        })
    }

    pub fn summary(&self) -> &ProjectMap {
        self.map.get_or_init(|| self.build_map())
    }

    fn build_map(&self) -> ProjectMap {
        let start = Instant::now();
        let mut dirs = BTreeMap::new();
        let mut exts = BTreeMap::new();
        let mut entries = BinaryHeap::with_capacity(33);
        let mut truncated = false;
        for path in &self.paths {
            let folder = path.split_once('/').map_or(".", |p| p.0);
            *dirs.entry(folder).or_default() += 1;
            let name = path.rsplit('/').next().unwrap();
            let ext = name
                .rsplit_once('.')
                .map(|p| p.1)
                .filter(|e| e.len() <= 16)
                .unwrap_or("other");
            *exts.entry(ext).or_default() += 1;
            if ENTRIES.contains(&name) || super::packages::marker(name) {
                // Match the stable inventory ordering without copying or
                // sorting every manifest path in a large monorepo.
                entries.push((
                    memchr::memchr_iter(b'/', path.as_bytes()).count(),
                    path.len(),
                    path,
                ));
                if entries.len() > 32 {
                    entries.pop();
                    truncated = true;
                }
            }
        }
        truncated |= dirs.len() > 48 || exts.len() > 16;
        ProjectMap {
            files: self.paths.len(),
            directories: top(dirs, 48),
            extensions: top(exts, 16),
            entrypoints: entries
                .into_sorted_vec()
                .into_iter()
                .map(|(_, _, p)| p.clone())
                .collect(),
            excluded: self.excluded,
            truncated,
            build_ms: (self.inventory_time + start.elapsed()).as_secs_f64() * 1000.,
        }
    }
}
