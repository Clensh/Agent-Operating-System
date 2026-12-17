mod support;
use agent_os::{
    project::{Git, Index, VersionControl},
    tools::Toolset,
};
use serde_json::json;
use std::fs;
use support::git;

#[test]
fn scoped_reads_and_edits_obey_the_full_inventory() {
    use agent_os::project::edit_file;
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/tracked.log"), "data").unwrap();
    git(root, &["add", "src/tracked.log"]);
    fs::write(root.join(".gitignore"), "*.log\nprivate/\n").unwrap();
    fs::create_dir(root.join("private")).unwrap();
    let visible = ["src/tracked.log", "src/file[1].rs", ":(glob)*", "-n"];
    let hidden = ["new.log", "private/hidden", ".env", "src/.env.local"];
    for path in visible.into_iter().chain(hidden) {
        fs::write(root.join(path), "data").unwrap();
    }
    symlink("src/tracked.log", root.join("alias")).unwrap();
    let index = Index::load(root).unwrap();
    let hash = index.page("src/tracked.log", 1, 1, None).unwrap().sha256;
    let read = std::process::Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .env("GIT_GLOB_PATHSPECS", "1")
        .args(["read", ":(glob)*"])
        .output()
        .unwrap();
    assert!(read.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&read.stdout).unwrap()["sha256"],
        hash
    );
    let mut tools = Toolset::once(root.to_owned());
    for path in visible
        .into_iter()
        .chain(hidden)
        .chain(["alias", "src", "src/*", "../foo"])
    {
        let allowed = index.page(path, 1, 1, None).is_ok();
        assert_eq!(allowed, visible.contains(&path), "{path}");
        let read = tools.call("read_excerpt", &json!({"path":path}));
        assert_eq!(read.is_ok(), allowed, "{path}: {read:?}");
        let edit = edit_file(
            root,
            json!({"path":path,"expected_sha256":hash,
            "changes":[{"old":"data","new":"updated"}]}),
            false,
        );
        assert_eq!(edit.is_ok(), allowed, "{path}: {edit:?}");
    }
    assert_eq!(
        tools.call("project_map", &json!({})).unwrap()["files"],
        index.summary().files
    );
}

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
    let mut tools = Toolset::once(p.to_owned());
    assert!(
        tools
            .call("read_excerpt", &json!({"path":"extra/test.rs"}))
            .is_err()
    );
    assert!(
        tools
            .call("read_excerpt", &json!({"path":"api/test.rs"}))
            .is_ok()
    );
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

#[test]
fn summary_ranks_tied_names_and_counts_scattered_root_files_once() {
    use agent_os::project::{Changes, Inventory};
    use std::{collections::BTreeMap, path::Path};

    struct Unsorted(Vec<String>);
    impl VersionControl for Unsorted {
        fn inventory(&self, _: &Path, out: &mut Inventory) -> anyhow::Result<()> {
            for path in self.0.iter().rev() {
                out.add(path.as_bytes())?;
            }
            out.add(b"a/start.rs")?;
            out.add(b".env")
        }
        fn changes(&self, _: &Path) -> anyhow::Result<Changes> {
            anyhow::bail!("read-only snapshot")
        }
    }

    let root = tempfile::tempdir().unwrap();
    let mut paths: Vec<String> = [
        "a/start.rs",
        "a/b/end.rs",
        "z",
        "a.txt",
        "a.x/y",
        "µ.toml",
        "c/README.md",
        ".gitignore",
        "y.dll",
        "main.go",
        "q.0123456789abcdef0",
        "c/file.",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for i in 0..117 {
        paths.push(format!("f{i:03}/pkg/Cargo.toml"));
        for k in 0..=i % 4 {
            paths.push(format!("f{i:03}/a.file{k}.ext{}", i % 23));
        }
    }
    let mut dirs = BTreeMap::new();
    let mut exts = BTreeMap::new();
    let mut entries = Vec::new();
    for p in &paths {
        *dirs
            .entry(p.split_once('/').map_or(".", |pair| pair.0))
            .or_insert(0usize) += 1;
        let name = p.rsplit('/').next().unwrap();
        let ext = name
            .rsplit_once('.')
            .map(|pair| pair.1)
            .filter(|e| e.len() <= 16)
            .unwrap_or("other");
        *exts.entry(ext).or_insert(0usize) += 1;
        if matches!(name, "Cargo.toml" | "main.go" | "README.md") {
            entries.push(p.clone());
        }
    }
    fn ranked(totals: BTreeMap<&str, usize>, cap: usize) -> Vec<(String, usize)> {
        let mut pairs = totals
            .into_iter()
            .map(|(name, n)| (name.to_owned(), n))
            .collect::<Vec<_>>();
        pairs.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        pairs.truncate(cap);
        pairs
    }
    entries.sort_by_key(|s| (s.matches('/').count(), s.len(), s.clone()));
    let index = Index::from_backend(root.path(), &Unsorted(paths.clone())).unwrap();
    let report = index.summary();
    assert_eq!(
        (report.files, report.excluded, report.truncated),
        (paths.len(), 1, true)
    );
    assert_eq!(report.directories, ranked(dirs, 48));
    assert_eq!(report.extensions, ranked(exts, 16));
    assert_eq!(report.entrypoints, entries[..32]);
}
