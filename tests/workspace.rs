mod support;
use agent_os::{
    project::{Git, Index, VersionControl, resolve},
    protocol,
    tools::Toolset,
};
use serde_json::Value;
use std::{fs, os::unix::fs::symlink};
use support::git;
use tempfile::tempdir;

#[cfg(target_os = "linux")]
#[test]
fn guarded_replacement_preserves_names_but_refreshes_bytes_and_ignore_rules() {
    use serde_json::json;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/code.rs"), "before").unwrap();
    fs::write(root.join(".gitignore"), "*.out\n").unwrap();
    let mut tools = Toolset::new(root.to_owned());
    let map = tools.call("project_map", &json!({})).unwrap();
    let index = Index::load(root).unwrap();
    let edit = |path, old, new| {
        let sha = index.page(path, 1, 1, None).unwrap().sha256;
        index
            .edit(
                json!({"path":path, "expected_sha256":sha,
            "changes":[{"old":old,"new":new}]}),
                true,
            )
            .unwrap();
        sha
    };
    let sha = edit("src/code.rs", "before", "after");
    assert_eq!(map, tools.call("project_map", &json!({})).unwrap());
    let args = json!({"path":"src/code.rs"});
    let result = tools.call("read_excerpt", &args).unwrap();
    assert_eq!(result["lines"], json!(["after"]));
    assert_ne!(result["sha256"], sha);
    edit("src/code.rs", "after", "");
    assert_eq!(map, tools.call("project_map", &json!({})).unwrap());
    edit(".gitignore", "*.out", "*.rs");
    assert!(tools.call("read_excerpt", &args).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn delayed_writer_close_during_a_swap_preserves_only_unchanged_visibility() {
    use rustix::fs::{RenameFlags, renameat_with};
    use serde_json::json;
    use std::io::Write;

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::write(root.join("code.rs"), "before").unwrap();
    fs::write(root.join(".gitignore"), "*.out\n").unwrap();
    let dir = fs::File::open(root).unwrap();
    let mut tools = Toolset::new(root.to_owned());
    let map = tools.call("project_map", &json!({})).unwrap();
    let args = json!({"path":"code.rs"});
    for (n, value) in ["one", "two", "ignored"].into_iter().enumerate() {
        let held = fs::OpenOptions::new()
            .write(true)
            .open(root.join("code.rs"))
            .unwrap();
        let temp = format!(".aos-edit-{}", uuid::Uuid::new_v4());
        let mut next = fs::File::create_new(root.join(&temp)).unwrap();
        next.write_all(value.as_bytes()).unwrap();
        if n == 2 {
            fs::write(root.join(".gitignore"), "*.rs\n").unwrap();
        }
        // A child can release the prior file descriptor on either side of
        // the swap, while the old inode has one of two different names.
        let swap = || renameat_with(&dir, &temp, &dir, "code.rs", RenameFlags::EXCHANGE).unwrap();
        if n == 0 {
            drop(held);
            swap();
        } else {
            swap();
            drop(held);
        }
        fs::remove_file(root.join(temp)).unwrap();
        drop(next);
        if n < 2 {
            assert_eq!(map, tools.call("project_map", &json!({})).unwrap());
            assert_eq!(
                tools.call("read_excerpt", &args).unwrap()["lines"],
                json!([value])
            );
        } else {
            assert!(tools.call("read_excerpt", &args).is_err());
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn two_ordinary_moves_cannot_pose_as_an_exchange() {
    use serde_json::json;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    let dest = root.join("old.txt");
    fs::write(&dest, "original").unwrap();
    let mut tools = Toolset::new(root.to_owned());
    assert_eq!(tools.call("project_map", &json!({})).unwrap()["files"], 1);
    let scratch = root.join(format!(".aos-edit-{}", uuid::Uuid::new_v4()));
    let file = fs::File::create(&scratch).unwrap();
    // Both moves generate the same names as RENAME_EXCHANGE, but the
    // destination is gone and the original inventory must be discarded.
    fs::rename(&scratch, &dest).unwrap();
    fs::rename(&dest, &scratch).unwrap();
    fs::remove_file(scratch).unwrap();
    assert_eq!(tools.call("project_map", &json!({})).unwrap()["files"], 0);
    drop(file);
}

#[cfg(target_os = "linux")]
#[test]
fn live_index_reconciles_nested_renames_and_ignore_changes_without_waiting() {
    use std::io::Write;

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("src/nested/a.rs"), "a").unwrap();
    fs::create_dir_all(root.join(".git/info")).unwrap();
    let rules = [".gitignore", "src/.gitignore", ".git/info/exclude"].map(|path| {
        fs::write(root.join(path), "out/\n").unwrap();
        let held = fs::OpenOptions::new()
            .write(true)
            .open(root.join(path))
            .unwrap();
        (path, held)
    });
    let mut tools = Toolset::new(root.to_owned());
    let first = tools.call("project_map", &serde_json::json!({})).unwrap();
    fs::write(root.join("src/nested/a.rs"), "edited").unwrap();
    assert_eq!(
        tools
            .call(
                "read_excerpt",
                &serde_json::json!({"path":"src/nested/a.rs"})
            )
            .unwrap()["lines"],
        serde_json::json!(["edited"])
    );
    assert_eq!(
        first,
        tools.call("project_map", &serde_json::json!({})).unwrap()
    );
    let mut matches = || {
        tools
            .call("find_files", &serde_json::json!({"query":".rs"}))
            .unwrap()["results"]
            .clone()
    };
    assert_eq!(matches(), serde_json::json!(["src/nested/a.rs"]));
    fs::rename(root.join("src/nested/a.rs"), root.join("src/nested/b.rs")).unwrap();
    assert_eq!(matches(), serde_json::json!(["src/nested/b.rs"]));
    for (path, held) in &rules {
        // A second handle can outlive the writer. Both a same-size write
        // and a truncation must take effect before the final close.
        let mut writer = held.try_clone().unwrap();
        writer.write_all(b"*.rs\n").unwrap();
        drop(writer);
        assert_eq!(matches(), serde_json::json!([]), "{path} after write");
        held.set_len(0).unwrap();
        assert_eq!(
            matches(),
            serde_json::json!(["src/nested/b.rs"]),
            "{path} after truncate"
        );
    }
    drop(rules);
    assert_eq!(matches(), serde_json::json!(["src/nested/b.rs"]));
}

#[test]
fn index_follows_a_workspace_without_following_symlinks() {
    let tmp = tempdir().unwrap();
    let p = tmp.path().join("Demo");
    fs::create_dir(&p).unwrap();
    git(&p, &["init", "-q", "-b", "topic"]);
    fs::write(tmp.path().join("private"), "outside").unwrap();
    fs::create_dir(p.join("src")).unwrap();
    fs::write(p.join("src/lib.rs"), "line\npub fn original() {}").unwrap();
    git(&p, &["add", "src/lib.rs"]);
    fs::write(p.join("src/lib.rs"), "line\npub fn updated() {}").unwrap();
    fs::write(p.join(".env"), "outside").unwrap();
    fs::write(p.join(".gitignore"), "out/").unwrap();
    fs::create_dir(p.join("out")).unwrap();
    fs::write(p.join("out/data"), "outside").unwrap();
    symlink(tmp.path().join("private"), p.join("link")).unwrap();
    let index = Index::load(&p).unwrap();
    assert_eq!(index.find("LIB", 5).unwrap().results, ["src/lib.rs"]);
    assert!(index.grep("outside", 5).unwrap().results.is_empty());
    assert_eq!(index.grep("updated", 5).unwrap().results[0].line, 2);
    assert!(index.excerpt("../private", 1, 1).is_err());
    assert!(index.excerpt("link", 1, 1).is_err());
    let status = Git.changes(&p).unwrap();
    assert_eq!((status.staged, status.modified), (1, 1));
    assert!(!status.paths.iter().any(|x| x == ".env"));
    fs::rename(p.join("src"), p.join("was-src")).unwrap();
    symlink(tmp.path(), p.join("src")).unwrap();
    fs::write(tmp.path().join("lib.rs"), "outside").unwrap();
    assert!(index.excerpt("src/lib.rs", 1, 1).is_err());
    symlink(&p, tmp.path().join("alias")).unwrap();
    for invalid in ["alias", "../Demo", "/tmp", ".", "-a", "Demo/src"] {
        assert!(resolve(tmp.path(), invalid).is_err());
    }
}

#[test]
fn mcp_handles_legacy_discovery_notifications_and_broken_requests() {
    let input=br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
broken
{"jsonrpc":"2.0","id":2,"method":"server/discover"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"exec"}}
{"jsonrpc":"2.0","id":4,"method":"tools/list"}
{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}
{"jsonrpc":"2.0","id":6,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2099-01-01"}}}
"#;
    let mut output = vec![];
    protocol::serve(&input[..], &mut output, &mut Toolset::default()).unwrap();
    let lines = String::from_utf8(output).unwrap();
    let a: Vec<Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(a.len(), 7);
    assert_eq!(a[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(a[1]["error"]["code"], -32700);
    assert_eq!(a[2]["result"]["supportedVersions"][0], "2026-07-28");
    // Modern clients deserialize these as cacheable discovery results. Missing
    // fields cause the pinned Codex app server to reject the whole handshake.
    for msg in [&a[2], &a[5]] {
        assert_eq!(msg["result"]["cacheScope"], "private");
        assert!(msg["result"]["ttlMs"].is_u64());
        assert_eq!(msg["result"]["resultType"], "complete");
    }
    assert!(a[4]["result"].get("cacheScope").is_none());
    assert_eq!(a[6]["error"]["code"], -32014);
    assert_eq!(a[3]["result"]["isError"], true);
    let tools = a[4]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "file_context"));
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
}

#[test]
fn directory_pages_skip_entire_subtrees_and_reject_invalid_cursors() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("pkg/a")).unwrap();
    fs::create_dir_all(root.join("pkg/aa")).unwrap();
    for path in [
        "pkg/a.rs", "pkg/a/1", "pkg/a/2", "pkg/aa/3", "pkg/main", ".env",
    ] {
        fs::write(root.join(path), "data").unwrap();
    }
    let mut tools = Toolset::new(root.to_owned());
    let page = tools
        .call(
            "directory_tree",
            &serde_json::json!({"path":"pkg","limit":2}),
        )
        .unwrap();
    assert_eq!(page["files"], 5);
    assert_eq!(page["entries"][0]["path"], "pkg/a.rs");
    assert_eq!(page["entries"][1]["files"], 2);
    assert_eq!(page["next"], "pkg/aa/3");
    let next = tools
        .call(
            "directory_tree",
            &serde_json::json!({"path":"pkg","cursor":page["next"]}),
        )
        .unwrap();
    assert_eq!(next["entries"][0]["path"], "pkg/aa");
    assert_eq!(next["entries"][1]["path"], "pkg/main");
    assert!(next["next"].is_null());
    for key in ["pkg/a/2", "pkg/absent", "../outside", ".env"] {
        assert!(
            tools
                .call(
                    "directory_tree",
                    &serde_json::json!({"path":"pkg","cursor":key})
                )
                .is_err()
        );
    }
}
