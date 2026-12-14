mod support;
use agent_os::tools::Toolset;
use serde_json::json;
use std::fs;

#[test]
fn scoped_reference_pages_resume_at_the_next_hit_and_detect_shifted_lines() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    support::git(p, &["init", "-q"]);
    fs::create_dir_all(p.join("src/nested")).unwrap();
    fs::create_dir(p.join("src-old")).unwrap();
    let first = p.join("src/a.rs");
    fs::write(
        &first,
        "fn run() {}\nrerun run2 _run $run run$ ørun\nrerun(); run(); run();\n",
    )
    .unwrap();
    fs::write(p.join("src/nested/b.rs"), "run();\n").unwrap();
    fs::write(p.join("src/.env"), "run").unwrap();
    fs::write(p.join("src-old/c.rs"), "run();\n").unwrap();

    let mut tools = Toolset::new(p.into());
    let mut args = json!({"directory":"src","query":"run","limit":1});
    let call = "find_references";
    let a = tools.call(call, &args).unwrap();
    assert_eq!(a["results"][0]["line"], 1);
    args["cursor"] = a["next"].clone();
    assert!(args["cursor"].is_string());
    let b = tools.call(call, &args).unwrap();
    assert_eq!(b["results"][0]["line"], 3);
    assert!(tools.call("search_code", &args).is_err());
    let mut other = args.clone();
    other["query"] = json!("rerun");
    assert!(tools.call(call, &other).is_err());
    other["directory"] = json!("../src");
    assert!(tools.call(call, &other).is_err());
    let mut last = args.clone();
    last["cursor"] = b["next"].clone();
    let end = tools.call(call, &last).unwrap();
    assert_eq!(end["results"][0]["path"], "src/nested/b.rs");
    assert_eq!(end["truncated"], false);
    assert!(end.get("next").is_none());
    fs::write(&first, "run();\n").unwrap();
    assert!(tools.call(call, &args).is_err());
    fs::remove_file(p.join("src/nested/b.rs")).unwrap();
    last["refresh"] = json!(true);
    assert!(tools.call(call, &last).is_err());
}

#[test]
fn byte_budget_can_be_continued_even_when_first_page_has_no_matches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    let body = root.join("a");
    fs::write(&body, vec![b'a'; 512 * 1024]).unwrap();
    for i in 1..48 {
        fs::hard_link(&body, root.join(format!("body-{i}"))).unwrap();
    }
    fs::write(root.join("z.rs"), "pub fn at_the_end() {}\n").unwrap();
    let mut tools = Toolset::new(root.into());
    let mut args = json!({"query":"at_the_end"});
    for page in 0..=48 {
        let reply = tools.call("find_symbols", &args).unwrap();
        assert!(reply["scanned"].as_u64().unwrap() > 0);
        if reply["truncated"] == false {
            assert_ne!(page, 0);
            assert_eq!(reply["results"][0]["path"], "z.rs");
            return;
        }
        args["cursor"] = reply["next"].clone();
        assert!(args["cursor"].is_string());
    }
    panic!("scan failed to advance");
}

#[test]
fn search_excerpts_and_later_pages_share_a_file_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    let file = root.join("long.rs");
    let source = format!("pub fn delta() {{}}\n{}\ndelta();\n", "🎉".repeat(401));
    fs::write(&file, source).unwrap();
    let mut tools = Toolset::new(root.into());
    let hit = tools
        .call("find_references", &json!({"query":"delta"}))
        .unwrap();
    assert_eq!(hit["results"].as_array().unwrap().len(), 2);
    let digest = hit["file_hashes"]["long.rs"].as_str().unwrap();
    let mut args = json!({"path":"long.rs","expected_sha256":digest,"limit":2});
    let excerpt = tools.call("read_excerpt", &args).unwrap();
    assert_eq!(excerpt["sha256"], digest);
    assert_eq!(excerpt["next"], 3);
    assert_eq!(excerpt["truncated_lines"], json!([2]));
    assert_eq!(excerpt["lines"][1].as_str().unwrap().chars().count(), 400);
    args["start"] = excerpt["next"].clone();
    assert_eq!(
        tools.call("read_excerpt", &args).unwrap()["lines"],
        json!(["delta();"])
    );
    fs::write(file, "fn delta() {}\n\nthe_wrong_line();\n").unwrap();
    assert!(tools.call("read_excerpt", &args).is_err());
}

#[test]
fn path_replacement_invalidates_a_cursor_even_when_its_next_offset_is_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    support::git(root, &["init", "-q"]);
    for name in ["a", "z"] {
        fs::write(root.join(name), "x").unwrap();
    }
    let mut tools = Toolset::new(root.into());
    let mut args = json!({"query":"x","limit":1,"refresh":true});
    let page = tools.call("search_code", &args).unwrap();
    args["cursor"] = page["next"].clone();
    assert!(args["cursor"].is_string());
    fs::rename(root.join("a"), root.join("b")).unwrap();
    assert!(tools.call("search_code", &args).is_err());
}

#[test]
fn outline_pages_are_bound_to_the_source_hash() {
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    support::git(dir, &["init", "-q"]);
    let file = dir.join("reader.rs");
    std::fs::write(&file, "pub fn first() {}\npub fn next() {}\n").unwrap();
    let mut tools = agent_os::tools::Toolset::new(dir.into());
    let first = tools
        .call("file_outline", &json!({"path":"reader.rs","limit":1}))
        .unwrap();
    assert_eq!(first["symbols"][0]["name"], "first");
    let request =
        json!({"path":"reader.rs","offset":first["next"],"expected_sha256":first["sha256"]});
    let next = tools.call("file_outline", &request).unwrap();
    assert_eq!(next["symbols"][0]["name"], "next");
    assert!(next["next"].is_null());
    std::fs::write(&file, "pub fn changed() {}\n").unwrap();
    assert!(tools.call("file_outline", &request).is_err());
    assert!(
        tools
            .call("file_outline", &json!({"path":"reader.rs","offset":1}))
            .is_err()
    );
}
