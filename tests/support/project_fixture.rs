use super::{ci, workspace};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink};

fn recipe() -> Value {
    json!({"version":1,"steps":[{"id":"direct","memory_mib":90,"scratch_mib":1,"suite":{
    "fixture":{"path":"gold/rows","max_mib":1,"scratch":true},"case_memory_mib":10,
    "cases":[
        {"id":"lines","argv":["sh","-ec",r#"test -z "$AOS_FIXTURE";printf 'last\nfirst\n'"#],"fixture_access":"expect_lines"},
        {"id":"bytes","argv":["cat","gold/rows"],"fixture_access":"expect_stdout"},
        {"id":"writer","argv":["sh","-ec",r#"cmp "$AOS_FIXTURE" gold/rows;echo changed > "$AOS_FIXTURE""#]},
        {"id":"reader","argv":["sh","-ec",r#"cmp "$AOS_FIXTURE" gold/rows"#],"fixture_access":"read_only"},
        {"id":"again","argv":["sh","-ec",r#"cmp "$AOS_FIXTURE" gold/rows"#],"fixture_access":"read_only"}
    ]}}]})
}

#[test]
fn existing_project_data_stays_pinned_and_writes_go_to_a_private_file() {
    let dir = workspace();
    let root = dir.path().join("repo");
    let cache = dir.path().join("cache");
    ci::write(&root, recipe());
    let plan = ci::invoke(&root, &["plan"], true);
    assert_eq!(plan["steps"][0]["suite"]["fixture_path"], true);
    fs::create_dir(root.join("gold")).unwrap();
    let data = root.join("gold/rows");
    fs::write(&data, "first\nlast\n").unwrap();
    let run = ci::with_cache(&root, &cache, &["run"], true);
    let suite = &run["steps"][0]["suite"];
    assert_eq!(suite["fixture"]["source"], "project");
    assert_eq!(suite["passed"], 5);
    assert_eq!(suite["stdout_checks"], 2);
    assert_eq!(fs::read_to_string(&data).unwrap(), "first\nlast\n");
    // Replacing a whole directory changes the name without changing the open file.
    let mut recipe = recipe();
    recipe["steps"][0]["suite"]["cases"] = json!([{"id":"rename","fixture_access":"expect_stdout",
        "argv":["sh","-ec","mv gold original; mkdir gold; cat original/rows | tee gold/rows"]}]);
    ci::write(&root, recipe);
    let bad = ci::with_cache(&root, &cache, &["run"], false);
    assert!(
        bad["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("fixture")
    );
}

#[test]
fn fixture_paths_cannot_escape_the_checkout_or_follow_links() {
    let dir = workspace();
    let root = dir.path().join("repo");
    let cache = dir.path().join("cache");
    for invalid in [
        json!({"argv":["true"],"path":"rows"}),
        json!({"argv":null,"path":"rows"}),
        json!({"path":null,"argv":["true"]}),
        json!({"path":"../rows"}),
        json!({"path":"/etc/passwd"}),
        json!({"path":".env"}),
        json!({"path":"dir//rows"}),
        json!({"path":""}),
    ] {
        let mut recipe = recipe();
        recipe["steps"][0]["suite"]["fixture"] = invalid;
        recipe["steps"][0]["suite"]["fixture"]["max_mib"] = json!(1);
        ci::write(&root, recipe);
        assert!(ci::invoke(&root, &["plan"], false).is_null());
    }
    let mut recipe = recipe();
    recipe["steps"][0]["suite"]["cases"] = json!([{"id":"run","argv":["touch","started"]}]);
    ci::write(&root, recipe);
    fs::create_dir(root.join("gold")).unwrap();
    fs::write(root.join("source"), "secret\n").unwrap();
    symlink("../source", root.join("gold/rows")).unwrap();
    let failed = ci::with_cache(&root, &cache, &["run"], false);
    assert!(
        failed["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("fixture"),
        "{failed}"
    );
    assert!(!root.join("started").exists());
    fs::remove_file(root.join("gold/rows")).unwrap();
    fs::hard_link(root.join("source"), root.join("gold/rows")).unwrap();
    let failed = ci::with_cache(&root, &cache, &["run"], false);
    assert!(
        failed["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("fixture"),
        "{failed}"
    );
    assert!(!root.join("started").exists());
}
