mod support;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use support::git;

struct Project {
    dir: tempfile::TempDir,
    cache: tempfile::TempDir,
    root: PathBuf,
}
impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir_all(root.join(".aos")).unwrap();
        git(&root, &["init", "-q"]);
        fs::write(root.join("source"), "before").unwrap();
        // TMPDIR may be a small per-test RAM mount. Publish persistent
        // artifacts on the build volume, with the real free-space checks.
        let cache = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let p = Self { dir, cache, root };
        p.manifest(
            "cp source artifact",
            "cat \"$1\"; echo x >> tested; echo change > \"$1\"",
        );
        git(&p.root, &["add", "."]);
        p
    }
    fn manifest(&self, build: &str, test: &str) {
        let data = json!({"version":1,"steps":[
            {"id":"build","argv":["sh","-c",build,"build",self.dir.path().join("built")],
                "prepare":{"sources":["source"],"toolchain":"fixture-v1"}},
            {"id":"test","argv":["sh","-c",test,"sh","@artifact:build"],"after":["build"]}
        ]});
        fs::write(self.root.join(".aos/ci.json"), data.to_string()).unwrap();
    }
    fn cli(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_aos"));
        c.current_dir(&self.root)
            .env("XDG_CACHE_HOME", self.cache.path())
            .env("AOS_CONFIG", self.dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("SECRET_SENTINEL", "private")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    fn run(&self, args: &[&str], ok: bool) -> Value {
        result(self.cli().arg("ci").args(args).output().unwrap(), ok)
    }
    fn patch(&self, args: &[&str], ok: bool) -> Value {
        let digest = format!("{:x}", Sha256::digest(b"before"));
        let changes = json!({"edits":[{"path":"source","expected_sha256":digest,"changes":[{"old":"before","new":"after"}]}]});
        let mut child = self.cli().args(args).stdin(Stdio::piped()).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(changes.to_string().as_bytes())
            .unwrap();
        result(child.wait_with_output().unwrap(), ok)
    }
    fn object(&self, page: &Value) -> PathBuf {
        let key = page["steps"][0]["artifact"]["key"].as_str().unwrap();
        self.cache.path().join("agent-os/ci-v1").join(key)
    }
}

fn result(o: Output, ok: bool) -> Value {
    assert_eq!(o.status.success(), ok, "{o:?}");
    if !ok && o.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&o.stdout).unwrap()
}

fn status(page: &Value) -> &str {
    page["steps"][0]["artifact"]["status"].as_str().unwrap()
}
fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn prime_the_exact_patch_without_writing_the_worktree_and_always_retest() {
    let p = Project::new();
    let result = p.patch(&["ci", "prime", "--patch"], true);
    assert_eq!(status(&result), "built");
    assert_eq!(result["scope"]["full"], false);
    assert_eq!(result["steps"].as_array().unwrap().len(), 1);
    assert_eq!(read(p.root.join("source")), "before");
    assert!(!p.root.join("tested").exists());
    let old = p.run(&["run"], true);
    assert_eq!(old["steps"][1]["stdout"], "before");
    assert_eq!(status(&old), "built");
    p.patch(&["patch", "--apply"], true);
    p.patch(&["ci", "prime", "--patch"], false);
    for _ in 0..2 {
        let v = p.run(&["run"], true);
        assert_eq!(v["steps"][1]["stdout"], "after");
        assert_eq!(status(&v), "hit");
    }
    let fresh = p.run(&["run", "--fresh"], true);
    assert_eq!(status(&fresh), "fresh");
    assert_eq!(fresh["steps"][1]["stdout"], "after");
    assert_eq!(read(p.root.join("tested")), "x\nx\nx\nx\n");
    assert!(!p.root.join("artifact").exists());
}

#[test]
fn corrupted_and_misplaced_cache_entries_are_misses_and_tests_can_fail_on_hits() {
    let p = Project::new();
    let old = p.run(&["prime"], true);
    let entry = p.object(&old);
    let file = entry.read_dir().unwrap().next().unwrap().unwrap().path();
    fs::write(&file, b"broken").unwrap();
    assert_eq!(status(&p.run(&["run"], true)), "built");
    fs::write(p.root.join("source"), "late").unwrap();
    let current = p.run(&["prime"], true);
    let target = p.object(&current);
    fs::remove_dir_all(&target).unwrap();
    fs::rename(&entry, &target).unwrap();
    let page = p.run(&["run"], true);
    assert_eq!(status(&page), "built");
    assert_eq!(page["steps"][1]["stdout"], "late");
    p.manifest("cp source artifact", "exit 5");
    let page = p.run(&["run"], false);
    assert_eq!(status(&page), "hit");
    assert_eq!(page["steps"][1]["code"], 5);
}

#[test]
fn untracked_private_sources_unsafe_outputs_and_stale_material_are_rejected() {
    let p = Project::new();
    p.manifest("ln -s source artifact", "true");
    p.run(&["prime"], false);
    p.manifest(
        "test -z \"$SECRET_SENTINEL\" && cp source artifact",
        "echo changed > source",
    );
    assert_eq!(
        p.run(&["run"], false)["reason"],
        "Prepared inputs or the compiler changed during execution"
    );
    fs::remove_file(p.root.join("source")).unwrap();
    symlink("/etc/hosts", p.root.join("source")).unwrap();
    p.run(&["prime"], false);
    fs::remove_file(p.root.join("source")).unwrap();
    git(&p.root, &["rm", "--cached", "-q", "source"]);
    fs::write(p.root.join(".gitignore"), "source\n").unwrap();
    fs::write(p.root.join("source"), "ignored").unwrap();
    p.run(&["prime"], false);
}

#[test]
fn overlapping_preparation_and_verification_publish_once_and_never_promote_failures() {
    let p = Project::new();
    let counter = p.dir.path().join("built");
    p.manifest(
        r#"echo x >> "$1"; sleep 0.1; cp source artifact"#,
        "cat \"$1\"",
    );
    let first = p.cli().args(["ci", "prime"]).spawn().unwrap();
    let v = p.run(&["run"], true);
    let prime = result(first.wait_with_output().unwrap(), true);
    assert_eq!(read(counter), "x\n");
    assert!([status(&prime), status(&v)].contains(&"built"));
    assert_eq!(v["steps"][1]["stdout"], "before");
    p.manifest("cp source artifact; exit 1", "true");
    for _ in 0..2 {
        let page = p.run(&["prime"], false);
        assert_eq!(page["steps"][0]["code"], 1);
    }
}
