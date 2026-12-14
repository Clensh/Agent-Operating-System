mod support;

use agent_os::tools::Toolset;
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

#[test]
fn storage_counts_unique_files_under_known_roots_without_following_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("pkg/target/obj")).unwrap();
    fs::write(root.join("pkg/lib.rs"), "").unwrap();
    let private = root.join("pkg/target/obj/private-label");
    fs::write(&private, b"compiled").unwrap();
    fs::hard_link(&private, root.join("pkg/target/other")).unwrap();
    symlink(root, root.join("pkg/target/cycle")).unwrap();
    symlink(root, root.join("pkg/dist")).unwrap();
    fs::create_dir_all(root.join("pkg/build").join("deep/".repeat(26))).unwrap();
    let mut tools = Toolset::once(root.to_path_buf());
    let result = tools
        .call(
            "workspace_storage",
            &json!({"directory":"pkg","area":"target"}),
        )
        .unwrap();
    let row = &result["areas"][0];
    assert_eq!(row["files"], 1);
    assert_eq!(row["repeated_links"], 1);
    assert_eq!(row["logical_bytes"], 8);
    assert_eq!(row["skipped"], 1);
    assert_eq!(result["partial"], false);
    assert!(!result.to_string().contains("private-label"));
    for area in ["build", "dist"] {
        let partial = tools
            .call("workspace_storage", &json!({"directory":"pkg","area":area}))
            .unwrap();
        assert_eq!(partial["partial"], true);
        assert_eq!(partial["areas"][0]["files"], 0);
    }
    for args in [
        json!({"area":"../"}),
        json!({"area":".ssh"}),
        json!({"directory":"pkg/target"}),
        json!({"directory":"../"}),
    ] {
        assert!(tools.call("workspace_storage", &args).is_err());
    }
    assert_eq!(fs::read(&private).unwrap(), b"compiled");
}

#[test]
fn summaries_keep_only_top_folders_and_shallow_entries_in_stable_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    for i in 0..55 {
        fs::create_dir_all(root.join(format!("p{i:02}/nested"))).unwrap();
        for path in ["package.json", "nested/main.rs"] {
            fs::write(root.join(format!("p{i:02}/{path}")), "").unwrap();
        }
    }
    fs::write(root.join("p54/extra.rs"), "").unwrap();
    let mut tools = Toolset::once(root.to_path_buf());
    let map = tools.call("project_map", &json!({})).unwrap();
    assert_eq!(map["directories"][0], json!(["p54", 3]));
    assert_eq!(map["directories"][47], json!(["p46", 2]));
    assert_eq!(map["entrypoints"][31], "p31/package.json");
    assert_eq!(map["truncated"], true);
}
