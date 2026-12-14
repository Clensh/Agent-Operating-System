//! Resolve revision inputs once. All subsequent Git operations take pinned
//! commit IDs, so a branch moving during the review cannot mix two diffs.
use super::{Git, git};
use crate::project::delta;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn oid(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn revision(root: &Path, name: &str) -> Result<String> {
    ensure!(
        (1..=256).contains(&name.len())
            && !name.starts_with(['-', '/'])
            && !name.contains("..")
            && !name.contains("@{")
            && !name.contains(['^', '~', ':', '*', '?', '[', '\\'])
            && !name.chars().any(|c| c.is_control() || c.is_whitespace()),
        "expected a local ref or full commit ID"
    );
    let full;
    let reference = if name == "HEAD" || oid(name) {
        name
    } else {
        // Disambiguate short names explicitly, including branch/tag collisions.
        let candidates = if name.starts_with("refs/") {
            vec![name.to_owned()]
        } else {
            ["heads", "remotes", "tags"]
                .map(|group| format!("refs/{group}/{name}"))
                .to_vec()
        };
        let mut args = vec!["for-each-ref", "--format=%(refname)", "--"];
        args.extend(candidates.iter().map(String::as_str));
        full = git(root, &args, 256 * 1024)?;
        let mut found = std::str::from_utf8(&full)?
            .lines()
            .filter(|s| candidates.iter().any(|candidate| candidate == s));
        let id = found
            .next()
            .context("unknown local ref, check your branch or fetch separately")?;
        ensure!(
            found.next().is_none(),
            "ambiguous ref, use its full refs/ name"
        );
        id
    };
    let bytes = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
        128,
    )?;
    let id = std::str::from_utf8(&bytes)?.trim();
    ensure!(oid(id), "expected a commit");
    Ok(id.into())
}

impl Git {
    pub(crate) fn compare(root: &Path, base: &str, tip: &str, limit: usize) -> Result<Value> {
        ensure!(root.join(".git").exists(), "run at the checkout root");
        let base = revision(root, base)?;
        let tip = revision(root, tip)?;
        if tip == base {
            return Ok(
                json!({"base":base,"tip":tip,"merge_base":base,"ahead":0,"behind":0,
                "changes":delta::Scope::default(),"base_changes":delta::Scope::default(),
                "shared_paths":[],"partial":false,"includes_working_tree":false}),
            );
        }
        let raw = git(root, &["merge-base", "--all", &base, &tip], 4096)
            .context("no common ancestor in local history")?;
        let common = std::str::from_utf8(&raw)?.trim();
        ensure!(oid(common), "expected exactly one common ancestor");
        let counts = git(
            root,
            &[
                "rev-list",
                "--count",
                "--left-right",
                &format!("{base}...{tip}"),
                "--",
            ],
            128,
        )?;
        let mut fields = std::str::from_utf8(&counts)?.split_ascii_whitespace();
        let behind = fields
            .next()
            .context("missing base count")?
            .parse::<u64>()?;
        let ahead = fields.next().context("missing tip count")?.parse::<u64>()?;
        let changes = delta::stats(root, &[common, &tip], limit)?;
        let upstream = if behind == 0 {
            delta::Scope::default()
        } else {
            delta::stats(root, &[common, &base], limit)?
        };
        let overlap: Vec<_> = changes
            .files
            .iter()
            .filter(|x| upstream.files.iter().any(|y| x.path == y.path))
            .map(|x| &x.path)
            .collect();
        Ok(
            json!({"base":base,"tip":tip,"merge_base":common,"ahead":ahead,"behind":behind,
            "changes":changes,"base_changes":upstream,"shared_paths":overlap,
            "partial":changes.omitted>0||upstream.omitted>0,"includes_working_tree":false}),
        )
    }
}
