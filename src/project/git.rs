use super::{Changes, Inventory, VersionControl};
mod attribution;
mod compare;
mod hunks;
mod listing;
use anyhow::{Result, ensure};
use std::{path::Path, process::Command, time::Duration};

pub struct Git;

// A failed thread reservation must not turn a read-only query into a
// process panic. Keep one task on the caller, including on single-core
// machines and when memory or process slots are tight.
pub(super) fn lanes() -> usize {
    super::prefetch::lanes(true)
}

pub(super) fn pair<A: Send, B>(
    available: usize,
    left: impl Fn() -> Result<A> + Sync,
    right: impl FnOnce() -> Result<B>,
) -> Result<(A, B)> {
    if available <= 1 {
        return Ok((left()?, right()?));
    }
    std::thread::scope(|scope| {
        let Ok(worker) = std::thread::Builder::new().spawn_scoped(scope, &left) else {
            return Ok((left()?, right()?));
        };
        let b = right();
        let a = worker
            .join()
            .map_err(|_| anyhow::anyhow!("Git read interrupted"))??;
        Ok((a, b?))
    })
}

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
