use agent_os::project::{Git, Index, worktree};
use std::{fs, path::Path};

mod support;
use support::git;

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
    assert_eq!(
        index
            .checked_excerpt("src/parse.rs", 3, 1, Some(&ctx.sha256))
            .unwrap(),
        ["parse(x);"]
    );
    fs::write(&file, "pub fn new(){}").unwrap();
    assert_ne!(ctx.sha256, index.context("src/parse.rs").unwrap().sha256);
    assert!(
        index
            .checked_excerpt("src/parse.rs", 1, 1, Some(&ctx.sha256))
            .is_err()
    );
}

#[test]
fn review_distinguishes_index_worktree_binary_and_private_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init", "-b", "main"]);
    fs::write(p.join("two words.txt"), "base\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "initial"]);
    fs::write(p.join("two words.txt"), "base\nstaged\n").unwrap();
    fs::write(p.join(".env"), "excluded").unwrap();
    fs::write(p.join("blob"), b"\x00\x01").unwrap();
    git(p, &["add", "-f", "two words.txt", ".env", "blob"]);
    fs::write(p.join("two words.txt"), "staged\n").unwrap();
    fs::write(p.join("untracked"), "new").unwrap();
    let result = Git.review(p, 10).unwrap();
    assert_eq!((result.staged.omitted, result.staged.files.len()), (1, 2));
    assert!(result.staged.files[0].binary && result.staged.files[0].added.is_none());
    assert_eq!(result.staged.files[1].added, Some(1));
    assert_eq!(result.unstaged.files.len(), 1);
    let item = &result.unstaged.files[0];
    assert_eq!(
        (&*item.path, item.added, item.removed),
        ("two words.txt", Some(0), Some(1))
    );
}

#[test]
fn branch_review_uses_common_ancestor_and_reports_overlap_without_disclosing_filtered_paths() {
    use agent_os::tools::Toolset;
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init", "-b", "main"]);
    let commit = |label| {
        git(p, &["add", "."]);
        git(p, &["commit", "-qm", label]);
    };
    fs::write(p.join("shared file"), "base\n").unwrap();
    commit("start");
    let start = Git.history(p, None, 1).unwrap()[0].oid.clone();
    git(p, &["branch", "agent/work"]);
    fs::write(p.join("shared file"), "upstream\n").unwrap();
    commit("upstream");
    git(p, &["checkout", "-q", "agent/work"]);
    fs::write(p.join("shared file"), "feature\n").unwrap();
    fs::write(p.join(".env.secret"), "excluded\n").unwrap();
    commit("change");
    fs::write(p.join("binary"), b"x\0y").unwrap();
    commit("more");
    fs::write(p.join("unrelated"), "uncommitted").unwrap();
    git(p, &["add", "unrelated"]);
    let mut tools = Toolset::once(p.to_path_buf());
    let report = tools.call("git_compare", &json!({"base":"main"})).unwrap();
    assert_eq!(report["ahead"], 2);
    assert_eq!(report["behind"], 1);
    assert_eq!(report["merge_base"], start);
    assert_eq!(report["shared_paths"], json!(["shared file"]));
    assert_eq!(report["changes"]["files"][0]["binary"], true);
    assert_eq!(report["partial"], true);
    assert!(!report.to_string().contains(".env"));
    assert!(!report.to_string().contains("unrelated"));

    // Tracking changes branch statistics, never the CI input identity.
    let inputs = tools.call("git_fingerprint", &json!({})).unwrap();
    assert!(inputs["sha256"].is_string());
    assert_eq!(inputs["changes"], 1);
    git(p, &["branch", "--set-upstream-to=main"]);
    assert_eq!(tools.call("git_fingerprint", &json!({})).unwrap(), inputs);
    let status = tools.call("git_state", &json!({})).unwrap();
    assert_eq!(status["ahead"], 2);
    assert_eq!(status["behind"], 1);

    git(p, &["tag", "main"]);
    for bad in [
        "main",
        "-p",
        "a..b",
        "refs/heads/../HEAD",
        "HEAD^",
        "HEAD:shared file",
        "@{upstream}",
    ] {
        assert!(tools.call("git_compare", &json!({"base":bad})).is_err());
    }
    let by_name = tools
        .call(
            "git_compare",
            &json!({"base":"refs/heads/main","tip":"agent/work"}),
        )
        .unwrap();
    let by_id = tools
        .call(
            "git_compare",
            &json!({"base":report["base"],"tip":report["tip"]}),
        )
        .unwrap();
    assert_eq!(by_name, report);
    assert_eq!(by_id, report);
    // An annotated release tag can point to an annotated candidate.
    // Peel both levels using the pinned tag object and reject non-commits.
    git(
        p,
        &["tag", "-a", "candidate", "-m", "rc", "refs/heads/main"],
    );
    git(p, &["tag", "-a", "release", "-m", "final", "candidate"]);
    git(p, &["tag", "tree-only", "HEAD^{tree}"]);
    for base in ["candidate", "release", "refs/tags/release"] {
        let by_tag = tools.call("git_compare", &json!({"base":base})).unwrap();
        assert_eq!(by_tag, report, "{base}");
    }
    assert!(
        tools
            .call("git_compare", &json!({"base":"tree-only"}))
            .is_err()
    );
}

#[test]
fn ci_preflight_requires_a_visible_manifest_and_never_starts_its_commands() {
    use agent_os::tools::Toolset;
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut tools = Toolset::once(root.to_path_buf());
    let args = json!({"preflight":true});
    let file = root.join(".aos/ci.json");
    fs::create_dir(root.join(".aos")).unwrap();
    fs::write(&file, "{malformed").unwrap();
    let invalid = tools.call("ci_plan", &args).unwrap();
    assert_eq!(invalid["preflight"], "invalid_manifest");
    assert!(invalid.get("source").is_none());
    fs::write(
        &file,
        r#"{"version":1,"steps":[{"id":"test","argv":["touch","started"]}]}"#,
    )
    .unwrap();
    assert_eq!(
        tools.call("ci_plan", &args).unwrap()["preflight"],
        "git_unavailable"
    );
    git(root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), ".aos/\n").unwrap();
    assert_eq!(
        tools.call("ci_plan", &args).unwrap()["preflight"],
        "manifest_excluded"
    );
    git(root, &["add", "-f", ".aos/ci.json"]);
    let ready = tools.call("ci_plan", &args).unwrap();
    assert_eq!(ready["preflight"], "ready");
    assert_eq!(
        ready["source"],
        tools.call("git_fingerprint", &json!({})).unwrap()
    );
    assert_eq!(
        ready["manifest_sha256"],
        tools.call("ci_plan", &json!({})).unwrap()["manifest_sha256"]
    );
    assert!(ready.get("steps").is_none());
    assert!(!ready.to_string().contains("touch"));
    assert!(
        tools
            .call("ci_plan", &json!({"preflight":true, "base":"HEAD"}))
            .is_err()
    );
    assert!(tools.call("ci_plan", &json!({"preflight":"yes"})).is_err());
    assert!(!root.join("started").exists());
}
