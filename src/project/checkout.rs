//! Explicit CLI actions. Worktree mutation and authenticated forge traffic
//! are deliberately outside the read-only, offline MCP surface.
use super::{Git, VersionControl, git::git};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};

fn head(root: &Path) -> Result<String> {
    let output = git(root, &["rev-parse", "--verify", "HEAD^{commit}"], 128)?;
    Ok(std::str::from_utf8(&output)?.trim().to_owned())
}

/// Use the pinned commit, not a moving branch. Never copy uncommitted changes
/// or silently reuse a different agent's branch or directory.
pub fn worktree(root: &Path, label: &str) -> Result<Value> {
    ensure!(
        !label.is_empty()
            && label.len() <= 56
            && label.as_bytes()[0].is_ascii_alphanumeric()
            && label
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "use a short name containing letters, digits, hyphens and underscores"
    );
    let root = root.canonicalize()?;
    ensure!(root.join(".git").exists(), "run at the repository root");
    let origin = head(&root)?;
    let folder = root
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid repository name")?;
    let target = root.with_file_name(format!("{folder}--{label}"));
    ensure!(
        matches!(target.symlink_metadata(),Err(err) if err.kind()==std::io::ErrorKind::NotFound),
        "worktree target already exists"
    );
    let branch = format!("agent/{label}");
    let status = Command::new("git")
        .current_dir(&root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--no-track",
            "-b",
            &branch,
            "--",
        ])
        .arg(&target)
        .arg(&origin)
        .stdin(Stdio::null())
        .status()?;
    ensure!(
        status.success(),
        "Git could not create the worktree. Inspect git worktree list."
    );
    let actual = Git.changes(&target)?;
    ensure!(
        actual.revision.as_deref() == Some(&origin) && actual.branch.as_deref() == Some(&branch),
        "worktree changed during creation, inspect before use"
    );
    Ok(json!({"path":target,"branch":branch,"base":origin,"parent_changed":head(&root)?!=origin}))
}

/// Only report CI as referring to the local revision when both observations
/// of HEAD and the forge head SHA agree. Status entries can still be pending.
pub fn pull_request(root: &Path) -> Result<Value> {
    let before = head(root)?;
    let mut command = Command::new("gh");
    command
        .current_dir(root)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .args([
            "pr",
            "view",
            "--json",
            "number,url,headRefOid,reviewDecision,mergeStateStatus,statusCheckRollup",
        ]);
    let (status, data) = super::process::capture(
        &mut command,
        4 * 1024 * 1024,
        std::time::Duration::from_secs(20),
    )
    .context("check the installation and sign-in for GitHub CLI")?;
    ensure!(
        status.success(),
        "no accessible pull request. Check gh auth status and branch tracking."
    );
    let mut data: Value = serde_json::from_slice(&data)?;
    let after = head(root)?;
    data["matches_local_head"] = json!(before == after && data["headRefOid"] == after);
    data["local_head"] = json!(after);
    Ok(data)
}
