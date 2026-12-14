use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Default, Debug, Serialize)]
pub struct Changes {
    pub revision: Option<String>,
    pub branch: Option<String>,
    pub staged: usize,
    pub modified: usize,
    pub conflicts: usize,
    pub untracked: usize,
    pub ahead: u32,
    pub behind: u32,
    pub paths: Vec<String>,
    pub omitted: usize,
}

/// The native backend owns repository semantics. No external service or forge
/// account is required to provide a read-only workspace implementation.
pub trait VersionControl {
    fn inventory(&self, root: &Path) -> Result<Vec<u8>>;
    fn changes(&self, root: &Path) -> Result<Changes>;
}

pub struct Git;

pub(super) fn git(root: &Path, args: &[&str], max: usize) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(var);
    }
    let mut child = cmd
        .current_dir(root)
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
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start Git")?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(max as u64 + 1)
        .read_to_end(&mut data);
    if result.is_err() || data.len() > max {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(data.len() <= max, "Git output exceeded its safety budget");
    ensure!(status.success(), "Git could not inspect this working tree");
    Ok(data)
}
impl VersionControl for Git {
    fn inventory(&self, root: &Path) -> Result<Vec<u8>> {
        git(
            root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
            ],
            32 * 1024 * 1024,
        )
    }
    fn changes(&self, root: &Path) -> Result<Changes> {
        let data = git(
            root,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--ignore-submodules=all",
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
            if result.paths.len() < 60 && super::visible_path(name.trim_end_matches('/')) {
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
