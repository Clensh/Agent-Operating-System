//! Import a trusted GitHub project without accepting arbitrary URLs, Git
//! options, helper names or destination paths from the client.
use super::Client;
use crate::{command, project::files};
use anyhow::{Result, ensure};
use rustix::fs::{RenameFlags, renameat_with};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn component(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && !s.starts_with(['-', '.'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn destination<'a>(repository: &'a str, alias: Option<&'a str>) -> Result<(&'a str, &'a str)> {
    let path = repository.strip_suffix(".git").unwrap_or(repository);
    let Some((owner, repo)) = path.split_once('/') else {
        anyhow::bail!("expected OWNER/REPO");
    };
    let name = alias.unwrap_or(repo);
    ensure!(
        component(owner) && component(repo) && component(name),
        "expected a GitHub owner, repository and a single project name"
    );
    Ok((path, name))
}

fn room(dir: &Path) -> bool {
    rustix::fs::statvfs(dir)
        .is_ok_and(|s| (s.f_bavail as u64).saturating_mul(s.f_frsize as u64) > 1024 * 1024 * 1024)
}

impl Client<'_> {
    pub(super) async fn checkout(&self, repository: &str, alias: Option<&str>) -> Result<Value> {
        let (repo, name) = destination(repository, alias)?;
        let projects = self.home.join("Projects");
        let parent = files::directory(&projects)?;
        if projects.join(name).symlink_metadata().is_ok() {
            return Ok(json!({"state":"exists"}));
        }
        ensure!(room(&projects), "insufficient workspace capacity");
        let tmp = tempfile::Builder::new()
            .prefix(".aos-clone-")
            .tempdir_in(&projects)?;
        // Only this short-lived Git process can request the GitHub helper.
        // Leave credentials out of argv, the checkout and all forwarded output.
        let mut git = self.command("git");
        git.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "https")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "http.followRedirects=false",
                "-c",
                "transfer.fsckObjects=true",
                "-c",
                "credential.https://github.com.helper=!gh auth git-credential",
                "clone",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--template=",
                "--",
                &format!("https://github.com/{repo}.git"),
                ".",
            ]);
        let watch_space = async {
            while room(&projects) {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let result = command::step(git, tmp.path(), Duration::from_secs(300), watch_space).await?;
        if !result.ok || !room(&projects) || !tmp.path().join(".git").is_dir() {
            return Ok(json!({"state":"clone_failed"}));
        }
        // Never clobber another checkout, even one created during the fetch.
        let stage = tmp.path().file_name().expect("private staging directory");
        match renameat_with(&parent, stage, &parent, name, RenameFlags::NOREPLACE) {
            Ok(()) => {
                let _ = tmp.keep();
                Ok(json!({"state":"cloned","project":name}))
            }
            Err(rustix::io::Errno::EXIST) => Ok(json!({"state":"exists"})),
            Err(other) => Err(other.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_github_pair_and_a_local_component_are_accepted() {
        assert_eq!(
            destination("org/repo.js.git", None).unwrap(),
            ("org/repo.js", "repo.js")
        );
        assert_eq!(destination("a-b/c", Some("alias")).unwrap().1, "alias");
        for bad in [
            "../repo",
            "org/../repo",
            "org/--url",
            "https://github.com/a/b",
            "org/a?b",
            "org/a#b",
            "org/a\\b",
            "git@github.com:a/b",
            "localhost:2/p",
        ] {
            assert!(destination(bad, None).is_err());
        }
        for bad in ["", ".", "..", ".secret", "a/b", "-c", "a\nb"] {
            assert!(destination("a/b", Some(bad)).is_err());
        }
    }
}
