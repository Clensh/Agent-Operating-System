//! Name-only package discovery. Never evaluate build scripts or load a
//! repository's package manager to find out which subprojects exist.
use super::{Index, context, files, index::MANIFESTS};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_ROOTS: usize = 2048;
#[derive(Default, Serialize)]
struct Package<'a> {
    directory: &'a str,
    markers: Vec<&'a str>,
    owned_files: usize,
    test_paths: usize,
    examples: Vec<&'a str>,
}

#[derive(Default)]
pub(super) struct Catalog<'a> {
    roots: BTreeMap<&'a str, Package<'a>>,
    pub omitted: usize,
}

fn parent(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or((".", path))
}

pub(super) fn marker(name: &str) -> bool {
    MANIFESTS.contains(&name)
        || matches!(
            name,
            "pytest.ini"
                | "phpunit.xml"
                | "phpunit.xml.dist"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "go.sum"
                | "Gemfile.lock"
                | "composer.lock"
                | "uv.lock"
                | "build.zig.zon"
        )
        || matches!(
            name.rsplit_once('.'),
            Some((_, "csproj" | "vbproj" | "fsproj" | "sln" | "slnx"))
        )
}

impl<'a> Catalog<'a> {
    pub fn from_paths(paths: &'a [String]) -> Self {
        let mut catalog = Catalog::default();
        for path in paths {
            let (directory, name) = parent(path);
            if !marker(name) {
                continue;
            }
            if catalog.roots.len() >= MAX_ROOTS && !catalog.roots.contains_key(directory) {
                catalog.omitted += 1;
                continue;
            }
            let item = catalog.roots.entry(directory).or_insert_with(|| Package {
                directory,
                ..Default::default()
            });
            if item.markers.len() < 24 {
                item.markers.push(name);
            } else {
                catalog.omitted += 1;
            }
        }
        catalog
    }

    pub fn owner(&self, path: &str) -> Option<&'a str> {
        if self.roots.is_empty() {
            return None;
        }
        let (mut dir, _) = parent(path);
        for _ in 0..64 {
            if let Some(item) = self.roots.get(dir) {
                return Some(item.directory);
            }
            if dir == "." {
                break;
            }
            dir = parent(dir).0;
        }
        None
    }
}

impl Index {
    pub(crate) fn packages(
        &self,
        directory: &str,
        offset: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Value> {
        let (prefix, paths) = self.subtree(directory)?;
        let inventory = files::digest(&format!("{}\0{prefix}", self.signature()));
        ensure!(
            offset == 0 || expected.is_some(),
            "continued package lists require expected_inventory"
        );
        ensure!(
            expected.is_none_or(|s| s == inventory),
            "file inventory changed, restart package discovery"
        );
        let mut catalog = Catalog::from_paths(paths);
        let mut unassigned = 0;
        // Paths are sorted lexicographically, so siblings share the same
        // parent directory and therefore the exact same owning package.
        let mut cached_parent: Option<&str> = None;
        let mut cached_owner: Option<&str> = None;
        for path in paths {
            let (dir_key, _) = parent(path);
            let owner = if cached_parent == Some(dir_key) {
                cached_owner
            } else {
                let found = catalog.owner(path);
                cached_parent = Some(dir_key);
                cached_owner = found;
                found
            };
            if let Some(dir) = owner
                && let Some(item) = catalog.roots.get_mut(dir)
            {
                item.owned_files += 1;
                if context::test_path(path) {
                    item.test_paths += 1;
                    if item.examples.len() < 3 {
                        item.examples.push(path.as_str())
                    }
                }
            } else {
                unassigned += 1;
            }
        }
        let count = catalog.roots.len();
        ensure!(offset <= count, "invalid package offset");
        let rows: Vec<_> = catalog.roots.values().skip(offset).take(limit).collect();
        let end = offset + rows.len();
        Ok(
            json!({"inventory_sha256":inventory,"packages":rows,"unassigned_files":unassigned,
            "roots":count,"omitted_markers":catalog.omitted,"next":(end<count).then_some(end),
            "note":"Each visible path counts toward its nearest marked folder. Test paths are filename hints. Markers do not prove a build or test exists."}),
        )
    }
}
