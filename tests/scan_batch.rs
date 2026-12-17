mod support;

use agent_os::tools::Toolset;
use serde_json::{Value, json};
use std::fs;

fn compare(server: &mut Toolset, calls: &Value, saved: usize) -> Value {
    let reply = server.call("batch", &json!({"calls":calls})).unwrap();
    let rows = reply["results"].as_array().unwrap();
    let calls = calls.as_array().unwrap();
    assert_eq!(rows.len(), calls.len());
    for (row, call) in rows.iter().zip(calls) {
        let tool = call["tool"].as_str().unwrap();
        let single = server.call(tool, &call["arguments"]);
        match single {
            Ok(mut expected) => {
                let mut actual = row["result"].clone();
                for page in [&mut expected, &mut actual] {
                    assert!(
                        page.as_object_mut()
                            .unwrap()
                            .remove("elapsed_ms")
                            .unwrap()
                            .is_number()
                    );
                }
                assert_eq!(actual, expected, "{call}");
            }
            Err(err) => {
                assert_eq!(
                    row["error"].as_str(),
                    Some(err.to_string().as_str()),
                    "{call}"
                );
                assert!(row.get("result").is_none());
            }
        }
    }
    assert_eq!(reply["scans_saved"], saved);
    reply
}

#[test]
fn text_and_traces_share_reads_but_keep_their_own_cursors_and_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.rs"), "fn lookup() {}\nlookup();\n").unwrap();
    fs::write(root.join("src/b.rs"), "fn other() {lookup();}\nlookup();\n").unwrap();
    fs::write(root.join("src/c.rs"), "fn lookup() {other();}\n").unwrap();
    fs::write(root.join("src/d.bin"), b"lookup\0()\n").unwrap();
    fs::write(root.join("outside.rs"), "fn lookup() {}\n").unwrap();
    let mut server = Toolset::new(root.to_owned());
    let mut calls = json!([
        {"tool":"trace_symbols","arguments":{"directory":"src","symbols":["lookup","other"],"limit":1}},
        {"tool":"find_references","arguments":{"directory":"src","query":"lookup","limit":2}},
        {"tool":"search_code","arguments":{"directory":"src","query":"fn","limit":1}},
        {"tool":"trace_symbols","arguments":{"directory":"src","symbols":["other"]}},
        {"tool":"trace_symbols","arguments":{"symbols":["lookup"]}},
        {"tool":"find_symbols","arguments":{"query":"lookup"}}
    ]);
    let first = compare(&mut server, &calls, 4);
    for i in 0..3 {
        let token = &first["results"][i]["result"]["next"];
        assert!(token.as_str().unwrap().starts_with("1:0:"));
        calls[i]["arguments"]["cursor"] = token.clone();
    }
    let second = compare(&mut server, &calls, 3);
    assert_eq!(
        second["results"][0]["result"]["results"][0]["path"],
        "src/b.rs"
    );
    assert_eq!(second["results"][3]["result"]["skipped"], 1);
    // A trace cursor must not authorize the same offset for a different query.
    calls[1]["arguments"]["cursor"] = calls[0]["arguments"]["cursor"].clone();
    calls[3]["arguments"]["symbols"] = json!(["other", "other"]);
    let bad = compare(&mut server, &calls, 2);
    for i in [1, 3] {
        assert!(bad["results"][i]["error"].is_string());
    }
}

#[test]
fn copies_keep_source_checks_local_to_each_selection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    let block = "let x = lookup();\n  emit(x);\n";
    fs::write(root.join("a.rs"), block).unwrap();
    fs::write(root.join("b.rs"), block.repeat(3)).unwrap();
    fs::write(root.join("c.rs"), "let x = lookup();\nemit(x);").unwrap();
    fs::write(root.join("d.rs"), "fn lookup() {}").unwrap();
    let mut server = Toolset::new(root.to_owned());
    let mut calls = json!([
        {"tool":"find_duplicates","arguments":{"path":"a.rs","start":1,"end":2,"limit":1}},
        {"tool":"trace_symbols","arguments":{"symbols":["lookup","emit"],"limit":1}},
        {"tool":"find_references","arguments":{"query":"lookup","limit":1}},
        {"tool":"find_duplicates","arguments":{"path":"b.rs","start":1,"end":2,"limit":1}},
        {"tool":"find_duplicates","arguments":{"path":"c.rs","start":1,"end":2,"expected_sha256":"stale"}},
        {"tool":"trace_symbols","arguments":{"symbols":["lookup","lookup"]}},
        {"tool":"search_code","arguments":{"query":"\n"}}
    ]);
    let first = compare(&mut server, &calls, 3);
    for i in [0, 1, 2, 3] {
        let next = first["results"][i]["result"]["next"].as_str().unwrap();
        assert!(next.starts_with("1:"));
        calls[i]["arguments"]["cursor"] = json!(next);
    }
    for i in [0, 3] {
        calls[i]["arguments"]["expected_sha256"] =
            first["results"][i]["result"]["source_sha256"].clone();
    }
    let next = compare(&mut server, &calls, 3);
    assert_eq!(next["results"][0]["result"]["results"][0]["start"], 3);
    // The second page of copies starts inside b.rs, the trace at its boundary.
    // Replacing a.rs must reject only the request depending on its old digest.
    fs::write(root.join("a.rs"), "let x = different();\n  emit(x);\n").unwrap();
    let updated = compare(&mut server, &calls, 2);
    assert!(updated["results"][0]["error"].is_string());
    assert_eq!(
        updated["results"][1]["result"]["results"][0]["path"],
        "b.rs"
    );
    calls[3]["arguments"]["cursor"] = calls[2]["arguments"]["cursor"].clone();
    let wrong = compare(&mut server, &calls, 1);
    assert!(wrong["results"][3]["error"].is_string());
}
