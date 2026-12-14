mod support;

use agent_os::project::Git;
use std::{fs, os::unix::fs::symlink};
use support::git;

#[test]
fn same_status_and_line_counts_do_not_hide_an_edit_or_a_different_staging_area() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let fingerprint = || Git.fingerprint(root).unwrap().sha256.unwrap();
    let file = root.join("a file.rs");
    fs::write(&file, "init").unwrap();
    let unborn = Git.fingerprint(root).unwrap();
    assert!(unborn.revision.is_none());
    assert_eq!(unborn.changes, 1);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let clean = fingerprint();
    fs::write(&file, "work").unwrap();
    let edited = fingerprint();
    fs::write(&file, "edit").unwrap();
    assert_ne!(fingerprint(), edited);
    git(root, &["add", "."]);
    fs::write(&file, "work").unwrap();
    let staged = fingerprint();
    assert_ne!(edited, staged);
    fs::write(&file, "more").unwrap();
    git(root, &["add", "."]);
    fs::write(&file, "work").unwrap();
    assert_ne!(fingerprint(), staged);
    fs::remove_file(&file).unwrap();
    let deleted = fingerprint();
    assert_ne!(deleted, clean);
    git(root, &["add", "-u"]);
    assert_ne!(fingerprint(), deleted);
    git(
        root,
        &[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            ".",
        ],
    );
    assert_eq!(fingerprint(), clean);
    let blob = root.join("untracked.bin");
    fs::write(&blob, [0, 1]).unwrap();
    let first = fingerprint();
    fs::write(&blob, [0, 2]).unwrap();
    assert_ne!(fingerprint(), first);
}

#[test]
fn ignored_data_is_out_of_scope_and_unreadable_or_private_inputs_withhold_the_digest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), "out/\n").unwrap();
    fs::create_dir(root.join("out")).unwrap();
    let initial = Git.fingerprint(root).unwrap().sha256;
    fs::write(root.join("out/ignored"), "build").unwrap();
    assert_eq!(Git.fingerprint(root).unwrap().sha256, initial);
    fs::write(root.join(".env"), "private").unwrap();
    fs::write(root.join("large"), vec![0; 512 * 1024 + 1]).unwrap();
    symlink("out/ignored", root.join("link")).unwrap();
    let partial = Git.fingerprint(root).unwrap();
    assert_eq!(partial.unverified, 3);
    assert!(partial.sha256.is_none());
    assert!(!serde_json::to_string(&partial).unwrap().contains(".env"));
}
