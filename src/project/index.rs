use super::{Git, Inventory, VersionControl, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{collections::BTreeMap, fs::File, path::Path, time::Instant};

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
    pub fn from_backend(root: &Path, vcs: &dyn VersionControl) -> Result<Self> {
        let start = Instant::now();
        let dir = files::directory(root)?;
        let mut inventory = Inventory::default();
        vcs.inventory(root, &mut inventory)?;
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
            if ENTRIES.contains(&name)
                || MANIFESTS.contains(&name)
                || matches!(ext, "csproj" | "sln" | "slnx" | "fsproj" | "vbproj")
            {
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
}
