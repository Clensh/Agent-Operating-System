mod summary;
use super::{Git, Inventory, VersionControl, files};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    fs::File,
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

// Context needs manifest names in priority order, while a scan checks
// membership for every path. Keep both representations in sync.
macro_rules! manifests {
    ($($name:literal),+ $(,)?) => {
        pub(super) const MANIFESTS: &[&str] = &[$($name),+];
        pub(super) fn manifest(name: &str) -> bool {
            matches!(name, $($name)|+)
        }
    }
}

manifests![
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
    pub(super) imports: Option<super::dependencies::Memo>,
    names: OnceLock<super::names::Names>,
    map: OnceLock<ProjectMap>,
    signature: OnceLock<String>,
    excluded: usize,
    inventory_time: Duration,
    pub built: Instant,
}

// A path can be replaced while a cached descriptor still references the
// renamed directory. Compare device and inode even without file watches.
fn same_directory(dir: &File, root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((dir.metadata(),root.symlink_metadata()),(Ok(a),Ok(b)) if b.is_dir() && a.dev()==b.dev() && a.ino()==b.ino())
}

fn regular(root: &File, path: &str) -> bool {
    path.len() <= 4096
        && files::open_relative(root, path, false)
            .and_then(|f| Ok(f.metadata()?))
            .is_ok_and(|m| m.is_file())
}

impl Index {
    pub(crate) fn matches_root(&self, path: &Path) -> bool {
        same_directory(&self.root, path)
    }

    pub(crate) fn retain_parsed_imports(&mut self) {
        self.imports = Some(Default::default());
    }

    pub fn load(root: &Path) -> Result<Self> {
        Self::from_backend(root, &Git)
    }

    // A standalone call or an edit requests only the literal path.
    pub(crate) fn for_file(root: &Path, path: &str) -> Result<Self> {
        Self::for_page(root, path, &[])
    }

    pub(crate) fn for_page(root: &Path, path: &str, recent: &[String]) -> Result<Self> {
        ensure!(files::visible_path(path), "path excluded");
        // When an agent alternates between pages, recheck previously
        // requested names in the same Git operation. Never merge snapshots
        // or expand a request to an entire directory on a miss.
        let index = if recent.is_empty() {
            Self::collect(root, |out| Git::list(root, Some(&[path]), out))?
        } else {
            let dir = files::directory(root)?;
            let mut names = vec![path];
            names.extend(
                recent
                    .iter()
                    .map(String::as_str)
                    .filter(|p| regular(&dir, p)),
            );
            Self::collect(root, |out| Git::list(root, Some(&names), out))?
        };
        ensure!(index.contains(path), "file is not in the project inventory");
        Ok(index)
    }

    pub(crate) fn for_files(root: &Path, paths: &[&str]) -> Result<Self> {
        let dir = files::directory(root)?;
        // Filter out directory arguments that would expand a pathspec and
        // prevent unrelated valid batch items from succeeding.
        let mut files: Vec<_> = paths.iter().copied().filter(|p| regular(&dir, p)).collect();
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
            imports: None,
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
}
