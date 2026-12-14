mod support;
use agent_os::{
    project::{Git, Index, VersionControl},
    tools::Toolset,
};
use serde_json::json;
use std::fs;
use support::git;

#[test]
fn replacing_a_checkout_cannot_serve_the_prior_directory_from_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("live");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("lib.rs"), "old").unwrap();
    let mut tools = Toolset::new(root.clone());
    let mut read = || {
        tools
            .call("read_excerpt", &json!({"path":"lib.rs"}))
            .unwrap()["lines"]
            .clone()
    };
    assert_eq!(read(), json!(["old"]));
    fs::rename(&root, dir.path().join("old")).unwrap();
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    fs::write(root.join("lib.rs"), "new").unwrap();
    assert_eq!(read(), json!(["new"]));
}

#[test]
fn sparse_worktrees_map_only_selected_paths() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    git(p, &["init", "-q"]);
    for folder in ["api", "extra"] {
        fs::create_dir(p.join(folder)).unwrap();
        fs::write(p.join(folder).join("test.rs"), "body").unwrap();
    }
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "fixture"]);
    git(p, &["sparse-checkout", "set", "api"]);
    assert!(!p.join("extra/test.rs").exists());
    let index = Index::load(p).unwrap();
    assert_eq!(index.summary().files, 1);
    assert!(index.contains("api/test.rs"));
    assert!(!index.contains("extra/test.rs"));
    assert_eq!(index.summary().excluded, 1);
}

#[test]
fn a_dirty_submodule_is_not_reported_as_a_clean_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let child = p.join("dependency");
    fs::create_dir(&child).unwrap();
    git(p, &["init", "-q"]);
    git(&child, &["init", "-q"]);
    fs::write(child.join("source"), "v1").unwrap();
    git(&child, &["add", "source"]);
    git(&child, &["commit", "-qm", "base"]);
    git(p, &["add", "dependency"]);
    git(p, &["commit", "-qm", "add gitlink"]);
    fs::write(child.join("source"), "v2").unwrap();
    let changes = Git.changes(p).unwrap();
    assert_eq!(changes.modified, 1);
    assert_eq!(changes.submodules, 1);
    assert_eq!(changes.paths, ["dependency"]);
    assert!(Git.fingerprint(p).unwrap().sha256.is_none());
}

#[test]
fn another_backend_can_map_and_search_without_git_or_its_path_format() {
    use agent_os::project::{Changes, Inventory};
    use std::path::Path;
    struct Snapshot;
    impl VersionControl for Snapshot {
        fn inventory(&self, _: &Path, out: &mut Inventory) -> anyhow::Result<()> {
            for path in [
                "module.rs",
                ".env",
                "../outside",
                "module.rs",
                "tests/unit.rs",
            ] {
                out.add(path.as_bytes())?;
            }
            Ok(())
        }
        fn changes(&self, _: &Path) -> anyhow::Result<Changes> {
            anyhow::bail!("read-only snapshot")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("tests")).unwrap();
    for file in ["module.rs", "tests/unit.rs", ".env"] {
        fs::write(root.join(file), "fn parse() {}").unwrap();
    }
    let index = Index::from_backend(root, &Snapshot).unwrap();
    assert_eq!(index.summary().files, 2);
    assert_eq!(index.summary().excluded, 2);
    let trace = index.trace(&["parse"], ".", None, 8).unwrap();
    assert_eq!(trace.results.len(), 2);
    assert!(trace.results[1].test_candidate);
    assert!(!root.join(".git").exists());
}
