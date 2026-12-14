use super::{Changes, Inventory, VersionControl};
use anyhow::{Result, ensure};
use std::{path::Path, process::Command, time::Duration};

pub struct Git;

/// Shared by the read-only CLI, MCP, console and queued Git checks.
pub(crate) fn inspection(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        // Callers supply file names, including literal pathspec metacharacters.
        // A shell's global glob or case settings must not change this lookup.
        "GIT_GLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
        "GIT_LITERAL_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
    ] {
        cmd.env_remove(var);
    }
    cmd.current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "protocol.allow=never",
        ]);
    cmd
}

pub(super) fn git(root: &Path, args: &[&str], max: usize) -> Result<Vec<u8>> {
    let mut cmd = inspection(root);
    cmd.args(args);
    let (status, data) = super::process::capture(&mut cmd, max, Duration::from_secs(8))?;
    ensure!(status.success(), "Git could not inspect this working tree");
    Ok(data)
}
impl Git {
    pub(super) fn list(root: &Path, path: Option<&str>, out: &mut Inventory) -> Result<()> {
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-t",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ];
        let limit = if let Some(path) = path {
            args.push(path);
            // Enough for all conflict stages of a long path. A directory
            // given in place of a file must never require an unbounded list.
            64 * 1024
        } else {
            33 * 1024 * 1024
        };
        let bytes = git(root, &args, limit)?;
        for entry in bytes.split(|&v| v == 0).filter(|r| !r.is_empty()) {
            ensure!(
                entry.len() >= 3 && entry[1] == b' ',
                "invalid inventory record"
            );
            // S is the skip-worktree bit, used by Git sparse checkouts.
            if entry[0] == b'S' {
                out.exclude()
            } else {
                out.add(&entry[2..])?
            }
        }
        Ok(())
    }
}

impl VersionControl for Git {
    fn inventory(&self, root: &Path, out: &mut Inventory) -> Result<()> {
        Self::list(root, None, out)
    }

    fn changes(&self, root: &Path) -> Result<Changes> {
        let data = git(
            root,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--ignore-submodules=none",
                "--untracked-files=normal",
            ],
            8 * 1024 * 1024,
        )?;
        Ok(parse(&data))
    }
}
fn parse(bytes: &[u8]) -> Changes {
    let mut result = Changes::default();
    let mut lines = bytes.split(|&v| v == 0);
    while let Some(raw) = lines.next() {
        let line = String::from_utf8_lossy(raw);
        if let Some(v) = line.strip_prefix("# branch.oid ") {
            if v != "(initial)" {
                result.revision = Some(v.to_owned());
            }
        } else if let Some(v) = line.strip_prefix("# branch.head ") {
            if v != "(detached)" {
                result.branch = Some(v.to_owned());
            }
        } else if let Some(v) = line.strip_prefix("# branch.ab ") {
            if let Some((a, b)) = v.split_once(" -") {
                result.ahead = a.trim_start_matches('+').parse().unwrap_or(0);
                result.behind = b.parse().unwrap_or(0);
            }
        } else {
            let fields = match raw.first() {
                Some(b'1' | b'2') if raw.len() > 4 => {
                    if raw.get(5) == Some(&b'S') {
                        result.submodules += 1;
                    }
                    if raw[2] != b'.' {
                        result.staged += 1;
                    }
                    if raw[3] != b'.' {
                        result.modified += 1;
                    }
                    if raw[0] == b'2' {
                        lines.next();
                        10
                    } else {
                        9
                    }
                }
                Some(b'u') => {
                    result.conflicts += 1;
                    11
                }
                Some(b'?') => {
                    result.untracked += 1;
                    2
                }
                _ => continue,
            };
            let name = line.splitn(fields, ' ').last().unwrap_or_default();
            if result.paths.len() < 60
                && std::str::from_utf8(raw).is_ok()
                && super::visible_path(name.trim_end_matches('/'))
            {
                result.paths.push(name.into());
            } else {
                result.omitted += 1;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn rename_consumes_old_name_and_unmerged_is_counted_once() {
        let c=super::parse(b"# branch.oid (initial)\0# branch.head trunk\0# branch.ab +4 -3\x002 RM N... 1 1 1 abc def R91 new name.rs\0? old.rs\0u UU N... 1 1 1 1 a b c conflict\0? .env\0");
        assert_eq!(
            (c.staged, c.modified, c.untracked, c.conflicts, c.omitted),
            (1, 1, 1, 1, 1)
        );
        assert_eq!((c.ahead, c.behind), (4, 3));
        assert_eq!(c.paths, ["new name.rs", "conflict"]);
        assert!(c.revision.is_none());
    }
}
