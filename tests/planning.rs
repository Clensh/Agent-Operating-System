mod support;
use agent_os::tools::Toolset;
use serde_json::json;
use std::fs;
use support::git;

#[test]
fn monorepo_ownership_is_unique_and_continuations_reject_inventory_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("web/tests")).unwrap();
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "lib.rs",
        "web/package.json",
        "web/tests/index.test.ts",
        "web/x.ts",
    ] {
        fs::write(root.join(path), "").unwrap();
    }
    let mut t = Toolset::new(root.to_owned());
    let first = t.call("project_packages", &json!({"limit":1})).unwrap();
    assert_eq!(first["packages"][0]["owned_files"], 3);
    assert_eq!(first["roots"], 2);
    let next = json!({"offset":first["next"],"expected_inventory":first["inventory_sha256"],"refresh":true});
    let last = t.call("project_packages", &next).unwrap();
    assert_eq!(last["packages"][0]["directory"], "web");
    assert_eq!(last["packages"][0]["test_paths"], 1);
    assert_eq!(last["packages"][0]["owned_files"], 3);
    fs::write(root.join("web/new.ts"), "").unwrap();
    assert!(t.call("project_packages", &next).is_err());
}

#[test]
fn planner_distinguishes_imports_markers_and_unverifiable_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    git(p, &["init", "-q"]);
    fs::create_dir(p.join("tests")).unwrap();
    for (name, body) in [
        ("Cargo.toml", ""),
        ("package.json", "{}"),
        ("tests/system.test.js", "import '../view.js';"),
        ("view.js", "import './logic.js';"),
        ("tests/logic.spec.js", ""),
        ("logic.js", "before"),
    ] {
        fs::write(p.join(name), body).unwrap();
    }
    git(p, &["add", "."]);
    git(p, &["commit", "-qm", "fixture"]);
    fs::write(p.join("logic.js"), "after").unwrap();
    let mut tools = Toolset::new(p.to_owned());
    let plan = tools.call("verification_plan", &json!({})).unwrap();
    let cmds = plan["checks"].as_array().unwrap();
    assert_eq!(cmds.len(), 3);
    assert_eq!(cmds[0]["runner"], "node");
    assert_eq!(
        cmds[0]["argv"],
        json!([
            "aos",
            "check",
            "node",
            "--expect",
            plan["current"]["sha256"]
        ])
    );
    assert!(
        cmds[1..]
            .iter()
            .all(|c| c["blocked"].is_string() && c["argv"].is_null())
    );
    assert_eq!(
        plan["test_candidates"],
        json!([
            {"path":"tests/system.test.js","reason":"import chain"},
            {"path":"tests/logic.spec.js","reason":"matching name"}
        ])
    );
    fs::write(p.join(".env"), "PRIVATE").unwrap();
    fs::remove_file(p.join("tests/logic.spec.js")).unwrap();
    let uncertain = tools.call("verification_plan", &json!({})).unwrap();
    assert_eq!(uncertain["review_full_suite"], true);
    assert!(uncertain["checks"][0]["argv"].is_null());
    assert_eq!(uncertain["removed"], 1);
    assert!(!uncertain.to_string().contains(".env"));
    assert!(!uncertain.to_string().contains("logic.spec"));
}
