//! One exact Git path, including a removal. Validate the raw record before
//! parsing the patch. A directory can match private descendants even with a
//! literal pathspec, so neither the user argument nor a quoted header suffices.
use super::{Git, git};
use crate::project::visible_path;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Serialize)]
struct Hunk {
    old_start: usize,
    old_lines: usize,
    new_start: usize,
    new_lines: usize,
    before: Vec<String>,
    after: Vec<String>,
    clipped: bool,
}

fn range(s: &str, sign: char) -> Result<(usize, usize)> {
    let span = s.strip_prefix(sign).context("invalid patch")?;
    let (n, len) = span.split_once(',').unwrap_or((span, "1"));
    Ok((n.parse()?, len.parse()?))
}

fn header(line: &str) -> Result<Hunk> {
    let mut fields = line.split_whitespace();
    let (old_start, old_lines) = range(fields.next().context("missing before range")?, '-')?;
    let (new_start, new_lines) = range(fields.next().context("missing after range")?, '+')?;
    ensure!(fields.next() == Some("@@"), "invalid hunk marker");
    Ok(Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        before: vec![],
        after: vec![],
        clipped: false,
    })
}

fn exact<'a>(data: &'a [u8], path: &str) -> Result<(&'a str, &'a [u8])> {
    if data.is_empty() {
        return Ok(("no_tracked_changes", data));
    }
    let mut fields = data.splitn(4, |b| *b == 0);
    let meta = std::str::from_utf8(fields.next().unwrap_or_default())?;
    ensure!(
        fields.next() == Some(path.as_bytes()) && fields.next() == Some(&[][..]),
        "expected the exact path of one changed file"
    );
    let modes: Vec<_> = meta
        .strip_prefix(':')
        .context("unresolved conflict")?
        .split_ascii_whitespace()
        .collect();
    ensure!(
        modes.len() == 5
            && modes[..2]
                .iter()
                .all(|m| matches!(*m, "000000" | "100644" | "100755")),
        "only regular tracked files can be reviewed"
    );
    let status = match modes[4] {
        "A" => "added",
        "D" => "deleted",
        "M" => "modified",
        _ => anyhow::bail!("unsupported change, inspect git_state"),
    };
    Ok((status, fields.next().context("missing patch")?))
}

impl Git {
    pub(crate) fn hunks(
        root: &Path,
        path: &str,
        scope: &str,
        offset: usize,
        limit: usize,
        expected: Option<&str>,
    ) -> Result<Value> {
        ensure!(visible_path(path), "path excluded");
        ensure!(
            matches!(scope, "staged" | "unstaged"),
            "expected staged or unstaged"
        );
        ensure!(
            offset == 0 || expected.is_some(),
            "continued hunks require expected_patch"
        );
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--patch-with-raw",
            "--relative",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--unified=0",
            "--inter-hunk-context=0",
            "--output-indicator-new=+",
            "--output-indicator-old=-",
        ];
        if scope == "staged" {
            args.push("--cached");
        }
        args.extend(["--", path]);
        let raw = git(root, &args, 2 * 1024 * 1024)?;
        let (status, patch) = exact(&raw, path)?;
        let mut digest = Sha256::new();
        digest.update(format!("{scope}\0{path}\0"));
        digest.update(&raw);
        let patch_sha256 = format!("{:x}", digest.finalize());
        ensure!(
            expected.is_none_or(|s| s == patch_sha256),
            "patch changed, refresh the review"
        );
        let mut hunks = Vec::new();
        let mut count = 0;
        let mut left = 80;
        let mut binary = false;
        let mut current = None;
        for line in patch.split(|b| *b == b'\n') {
            if let Some(marker) = line.strip_prefix(b"@@ ") {
                current = None;
                if count >= offset && hunks.len() < limit.clamp(1, 40) {
                    // Ignore the optional function context, which may be non-UTF-8.
                    let end = memchr::memmem::find(marker, b" @@").context("invalid hunk")? + 3;
                    hunks.push(header(std::str::from_utf8(&marker[..end])?)?);
                    current = hunks.last_mut();
                }
                count += 1;
            } else if line.starts_with(b"Binary files ") || line.starts_with(b"GIT binary patch") {
                binary = true;
            } else if let Some(h) = current.as_deref_mut() {
                let into = match line.first() {
                    Some(b'+') => &mut h.after,
                    Some(b'-') => &mut h.before,
                    _ => continue,
                };
                if left == 0 || into.len() >= 8 {
                    h.clipped = true;
                    continue;
                }
                let s = std::str::from_utf8(&line[1..]).context("patch text is not UTF-8")?;
                let snippet: String = s.chars().take(240).collect();
                h.clipped |= snippet.len() < s.len();
                into.push(snippet);
                left -= 1;
            }
        }
        ensure!(offset <= count, "invalid hunk offset");
        let next = offset + hunks.len();
        Ok(
            json!({"path":path,"scope":scope,"status":status,"patch_sha256":patch_sha256,
            "binary":binary,"hunks":hunks,"total_hunks":count,"next":(next<count).then_some(next),
            "includes_untracked":false}),
        )
    }
}
