mod support;

use agent_os::tools::Toolset;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink};

#[test]
fn scoped_reads_share_git_but_never_turn_into_a_project_listing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "ignored\n").unwrap();
    for file in ["ignored", "src/one", "src/other", "src/two", ".env", "*"] {
        fs::write(root.join(file), file).unwrap();
    }
    symlink("src/other", root.join("link")).unwrap();
    let mut tools = Toolset::once(root.to_owned());
    let paths = [
        "*", "src/two", "src/one", "link", "src", ".env", "ignored", "../one",
    ];
    let calls: Vec<_> = paths
        .iter()
        .map(|name| json!({"tool":"read_excerpt","arguments":{"path":name}}))
        .collect();
    let result = tools.call("batch", &json!({"calls":calls})).unwrap();
    let rows = result["results"].as_array().unwrap();
    for (i, p) in paths.iter().enumerate() {
        if i < 3 {
            assert_eq!(rows[i]["result"]["lines"][0], *p);
        } else {
            assert!(rows[i]["error"].is_string(), "{p}");
        }
    }
    let next = tools.call("project_map", &json!({})).unwrap();
    assert_eq!(next["files"], 6);
    let mut live = Toolset::new(root.to_owned());
    let request = json!({"calls":calls});
    assert_eq!(live.call("batch", &request).unwrap(), result);
    assert_eq!(
        live.call("read_excerpt", &json!({"path":"src/other"}))
            .unwrap()["lines"][0],
        "src/other"
    );
    assert_eq!(live.call("project_map", &json!({})).unwrap()["files"], 6);
    assert_eq!(
        live.call("find_files", &json!({"query":"one"})).unwrap()["results"],
        json!(["src/one"])
    );
}

#[test]
fn sharing_preserves_limits_hashes_and_independent_continuations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    let source = root.join("src/a.rs");
    fs::write(&source, "fn a() {}\nfn b() { a(); }\nfn a2() { a(); }\n").unwrap();
    fs::write(root.join("src/b.rs"), "fn b2() { a(); }").unwrap();
    fs::write(root.join("src/c.bin"), b"b\0a").unwrap();
    let mut server = Toolset::new(root.to_owned());
    let mut terms = json!([
        {"tool":"find_references","arguments":{"query":"a","directory":"src","limit":1}},
        {"tool":"search_code","arguments":{"query":"fn","directory":"src","limit":2}},
        {"tool":"find_symbols","arguments":{"query":"b","directory":"src"}},
        {"tool":"search_code","arguments":{"query":"missing"}}
    ]);
    let reply = server.call("batch", &json!({"calls":terms})).unwrap();
    assert_eq!(reply["scans_saved"], 2);
    for (i, term) in terms.as_array().unwrap().iter().enumerate() {
        let solo = server
            .call(term["tool"].as_str().unwrap(), &term["arguments"])
            .unwrap();
        let same = &reply["results"][i]["result"];
        for field in [
            "next",
            "scanned",
            "skipped",
            "results",
            "file_hashes",
            "truncated",
        ] {
            assert_eq!(solo[field], same[field]);
        }
    }
    for i in 0..2 {
        let token = &reply["results"][i]["result"]["next"];
        assert!(token.is_string());
        terms[i]["arguments"]["cursor"] = token.clone();
    }
    let more = server.call("batch", &json!({"calls":terms})).unwrap();
    assert_eq!(more["scans_saved"], 2);
    assert_eq!(more["results"][0]["result"]["results"][0]["line"], 2);
    assert_eq!(more["results"][1]["result"]["results"][0]["line"], 3);
    fs::write(source, "fn b() {}\n").unwrap();
    terms[1]["arguments"]["cursor"] = Value::Null;
    let stale = server.call("batch", &json!({"calls":terms})).unwrap();
    assert!(stale["results"][0]["error"].is_string());
    assert_eq!(
        stale["results"][1]["result"]["results"][0]["text"],
        "fn b() {}"
    );
    assert_eq!(stale["results"][2]["result"]["skipped"], 1);
}

#[test]
fn copied_blocks_exclude_the_source_and_bind_pages_to_both_documents() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    let block = "let x = lookup();\n    emit(x);\n";
    fs::write(root.join("a.rs"), block).unwrap();
    fs::write(
        root.join("b.rs"),
        "  let x = lookup();\nemit(x);\nlet x = lookup();\nemit(x);",
    )
    .unwrap();
    fs::write(root.join("c.rs"), "let x = lookup();\nemit(y);").unwrap();
    let mut t = Toolset::new(root.to_owned());
    let mut query = json!({"path":"a.rs","start":1,"end":2,"limit":1});
    let first = t.call("find_duplicates", &query).unwrap();
    assert_eq!(first["results"], json!([{"path":"b.rs","start":1,"end":2}]));
    assert!(first["file_hashes"]["b.rs"].is_string());
    query["cursor"] = first["next"].clone();
    let next = t.call("find_duplicates", &query).unwrap();
    assert_eq!(next["results"][0]["start"], 3);
    assert_eq!(next["truncated"], false);
    fs::write(root.join("b.rs"), block).unwrap();
    assert!(t.call("find_duplicates", &query).is_err());
    query["expected_sha256"] = first["source_sha256"].clone();
    query["cursor"] = Value::Null;
    fs::write(root.join("a.rs"), "changed\n").unwrap();
    assert!(t.call("find_duplicates", &query).is_err());
}
