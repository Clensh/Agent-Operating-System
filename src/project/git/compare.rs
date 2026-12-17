//! Resolve revision inputs once. All subsequent Git operations take pinned
//! commit IDs, so a branch moving during the review cannot mix two diffs.
use super::{Git, git};
use crate::project::delta;
use anyhow::{Context, Result, ensure};
use foldhash::HashSet;
use serde_json::{Value, json};
use std::{path::Path, thread};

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
    if name == "HEAD" || oid(name) {
        let bytes = git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{name}^{{commit}}"),
            ],
            128,
        )?;
        let id = std::str::from_utf8(&bytes)?.trim();
        ensure!(oid(id), "expected a commit");
        return Ok(id.into());
    }
    // Disambiguate short names and peel to a commit OID in a single Git call.
    let candidates = if name.starts_with("refs/") {
        vec![name.to_owned()]
    } else {
        ["heads", "remotes", "tags"]
            .map(|group| format!("refs/{group}/{name}"))
            .to_vec()
    };
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname)%00%(objecttype)%00%(objectname)%00%(*objecttype)%00%(*objectname)",
        "--",
    ];
    args.extend(candidates.iter().map(String::as_str));
    let full = git(root, &args, 256 * 1024)?;
    let mut found = std::str::from_utf8(&full)?.lines().filter_map(|line| {
        let mut fields = line.split('\0');
        let refname = fields.next()?;
        if !candidates.iter().any(|candidate| candidate == refname) {
            return None;
        }
        let kind = fields.next()?;
        let object = fields.next()?;
        let peeled_kind = fields.next().unwrap_or("");
        let peeled_object = fields.next().unwrap_or("");
        Some((kind, object, peeled_kind, peeled_object))
    });
    let (kind, object, peeled_kind, peeled_object) = found
        .next()
        .context("unknown local ref, check your branch or fetch separately")?;
    ensure!(
        found.next().is_none(),
        "ambiguous ref, use its full refs/ name"
    );
    let commit = if kind == "commit" {
        object
    } else if peeled_kind == "commit" {
        peeled_object
    } else {
        anyhow::bail!("expected a commit");
    };
    ensure!(oid(commit), "expected a commit");
    Ok(commit.into())
}

impl Git {
    /// Include staged-only changes, removed names, untracked files and dirty
    /// submodules. Invalid encoding or any truncation disables selection.
    pub(crate) fn ci_changes(root: &Path, base: &str) -> Result<(String, Vec<String>)> {
        ensure!(root.join(".git").exists(), "run at the checkout root");
        let id = revision(root, base)?;
        let diff = [
            "diff",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
        ];
        let mut work = diff.to_vec();
        work.extend([id.as_str(), "--"]);
        let mut staged = diff.to_vec();
        staged.extend(["--cached", id.as_str(), "--"]);
        let untracked = vec!["ls-files", "--others", "--exclude-standard", "-z"];
        let (r1, r2, r3) = thread::scope(|scope| {
            let h1 = scope.spawn(|| git(root, &work, 1024 * 1024));
            let h2 = scope.spawn(|| git(root, &staged, 1024 * 1024));
            let r3 = git(root, &untracked, 1024 * 1024);
            (
                h1.join().expect("git diff work thread"),
                h2.join().expect("git diff staged thread"),
                r3,
            )
        });
        let mut paths = std::collections::BTreeSet::new();
        for raw in [r1?, r2?, r3?] {
            for item in std::str::from_utf8(&raw)?.split_terminator('\0') {
                ensure!(crate::project::visible_path(item), "unclassified change");
                paths.insert(item.to_owned());
                ensure!(paths.len() <= 4096, "too many changes to classify");
            }
        }
        Ok((id, paths.into_iter().collect()))
    }

    pub(crate) fn compare(root: &Path, base: &str, tip: &str, limit: usize) -> Result<Value> {
        ensure!(root.join(".git").exists(), "run at the checkout root");
        let (base, tip) = thread::scope(|scope| {
            let h = scope.spawn(|| revision(root, base));
            let tip = revision(root, tip);
            (h.join().expect("git base revision thread"), tip)
        });
        let (base, tip) = (base?, tip?);
        if tip == base {
            return Ok(
                json!({"base":base,"tip":tip,"merge_base":base,"ahead":0,"behind":0,
                "changes":delta::Scope::default(),"base_changes":delta::Scope::default(),
                "shared_paths":[],"partial":false,"includes_working_tree":false}),
            );
        }
        let range = format!("{base}...{tip}");
        let (raw, counts) = thread::scope(|scope| {
            let h = scope.spawn(|| {
                git(root, &["merge-base", "--all", &base, &tip], 4096)
                    .context("no common ancestor in local history")
            });
            let counts = git(
                root,
                &["rev-list", "--count", "--left-right", &range, "--"],
                128,
            );
            (h.join().expect("git merge-base thread"), counts)
        });
        let raw = raw?;
        let common = std::str::from_utf8(&raw)?.trim();
        ensure!(oid(common), "expected exactly one common ancestor");
        let counts = counts?;
        let mut fields = std::str::from_utf8(&counts)?.split_ascii_whitespace();
        let behind = fields
            .next()
            .context("missing base count")?
            .parse::<u64>()?;
        let ahead = fields.next().context("missing tip count")?.parse::<u64>()?;
        let (changes, upstream) = if behind == 0 {
            (
                delta::stats(root, &[common, &tip], limit)?,
                delta::Scope::default(),
            )
        } else {
            let (changes, upstream) = thread::scope(|scope| {
                let h = scope.spawn(|| delta::stats(root, &[common, &tip], limit));
                let upstream = delta::stats(root, &[common, &base], limit);
                (h.join().expect("git diff tip thread"), upstream)
            });
            (changes?, upstream?)
        };
        let upstream_paths: HashSet<&str> =
            upstream.files.iter().map(|y| y.path.as_str()).collect();
        let overlap: Vec<_> = changes
            .files
            .iter()
            .filter(|x| upstream_paths.contains(x.path.as_str()))
            .map(|x| &x.path)
            .collect();
        Ok(
            json!({"base":base,"tip":tip,"merge_base":common,"ahead":ahead,"behind":behind,
            "changes":changes,"base_changes":upstream,"shared_paths":overlap,
            "partial":changes.omitted>0||upstream.omitted>0,"includes_working_tree":false}),
        )
    }
}
