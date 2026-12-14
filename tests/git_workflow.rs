use agent_os::project::{Git, Index, worktree};
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn separate_branch_shares_history_while_local_edits_stay_in_the_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Demo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-b", "main"]);
    fs::write(root.join("a [1].rs"), "pub fn alpha() {}\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "first"]);
    fs::write(root.join("a [1].rs"), "dirty").unwrap();
    for invalid in ["", "--force", "../escape", "a/b", "a\nb"] {
        assert!(worktree(&root, invalid).is_err());
    }
    let created = worktree(&root, "review").unwrap();
    let tree = Path::new(created["path"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(tree.join("a [1].rs")).unwrap(),
        "pub fn alpha() {}\n"
    );
    assert_eq!(fs::read_to_string(root.join("a [1].rs")).unwrap(), "dirty");
    assert!(worktree(&root, "review").is_err());
    let commits = Git.history(tree, Some("a [1].rs"), 10).unwrap();
    assert_eq!(commits[0].oid, created["base"]);
    assert_eq!(commits[0].subject, "first");
    assert!(Git.history(tree, Some(".env"), 10).is_err());
}

#[test]
fn code_context_discards_usages_and_comments_and_finds_nearest_instructions() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init"]);
    for folder in ["src", "tests"] {
        fs::create_dir(p.join(folder)).unwrap();
    }
    for path in [
        "AGENTS.md",
        "src/AGENTS.md",
        "Cargo.toml",
        "tests/parse.rs",
        "tests/auth.rs",
    ] {
        fs::write(p.join(path), "").unwrap();
    }
    let file = p.join("src/parse.rs");
    fs::write(
        &file,
        "// fn parse() {}\npub(crate) async fn parse(input: &str) {}\nparse(x);",
    )
    .unwrap();
    let index = Index::load(p).unwrap();
    let results = index.symbols("parse", 10).unwrap();
    assert_eq!(results.results.len(), 1);
    assert_eq!(results.results[0].line, 2);
    let ctx = index.context("src/parse.rs").unwrap();
    assert_eq!(ctx.instructions, ["src/AGENTS.md", "AGENTS.md"]);
    assert_eq!(ctx.manifests, ["Cargo.toml"]);
    assert_eq!(ctx.test_candidates, ["tests/parse.rs"]);
    fs::write(&file, "pub fn new(){}").unwrap();
    assert_ne!(ctx.sha256, index.context("src/parse.rs").unwrap().sha256);
}
