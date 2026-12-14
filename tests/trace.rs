mod support;

use agent_os::tools::Toolset;
use serde_json::json;
use std::fs;

#[test]
fn one_scan_groups_multiple_identifiers_and_rejects_stale_excerpts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::create_dir_all(root.join("pkg/tests")).unwrap();
    fs::write(root.join("pkg/a.rs"),
        "pub fn compile() { parse(); parse(); }\n// compile\nrecompile(); parse_old();\nfn parse() {}\n").unwrap();
    fs::write(root.join("pkg/tests/a.rs"), "compile();\n".repeat(12)).unwrap();
    fs::write(root.join("pkg/.env"), "parse()").unwrap();
    fs::write(root.join("other.rs"), "compile()").unwrap();
    let mut tools = Toolset::new(root.into());
    let mut args = json!({"symbols":["compile","parse"],"directory":"pkg","limit":1});
    let first = tools.call("trace_symbols", &args).unwrap();
    let file = &first["results"][0];
    assert_eq!(file["path"], "pkg/a.rs");
    assert_eq!(file["symbols"]["compile"]["lines"], json!([1, 2]));
    assert_eq!(file["symbols"]["parse"]["matching_lines"], 2);
    assert_eq!(file["symbols"]["parse"]["declarations"], json!([4]));
    assert_eq!(file["symbols"]["compile"]["declarations"], json!([1]));
    assert!(!first.to_string().contains("recompile"));
    assert_eq!(first["truncated"], true);
    args["cursor"] = first["next"].clone();
    let next = tools.call("trace_symbols", &args).unwrap();
    let test = &next["results"][0];
    assert_eq!(test["path"], "pkg/tests/a.rs");
    assert_eq!(test["test_candidate"], true);
    assert_eq!(
        test["symbols"]["compile"]["lines"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    assert_eq!(test["symbols"]["compile"]["matching_lines"], 12);
    assert_eq!(next["truncated"], false);
    args["symbols"] = json!(["parse"]);
    assert!(tools.call("trace_symbols", &args).is_err());
    let request = json!({"path":file["path"],"expected_sha256":file["sha256"]});
    assert!(tools.call("read_excerpt", &request).is_ok());
    fs::write(root.join("pkg/a.rs"), "new").unwrap();
    assert!(tools.call("read_excerpt", &request).is_err());
}

#[test]
fn trace_agrees_with_individual_references_across_skips_and_unicode_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    support::git(root, &["init", "-q"]);
    fs::write(
        root.join("a.rs"),
        "π π π\n_π π_extra π0\nrun(); $run();\nø_run(); $run\nøπ\n",
    )
    .unwrap();
    fs::write(root.join("b.bin"), b"\0run").unwrap();
    fs::write(root.join("c.rs"), [0xff, 0xab]).unwrap();
    let mut tools = Toolset::new(root.into());
    let symbols = ["π", "run", "$run"];
    let result = tools
        .call("trace_symbols", &json!({"symbols":symbols}))
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"trace_symbols","arguments":{"symbols":symbols}}});
    let mut buffer = Vec::new();
    agent_os::protocol::serve(request.to_string().as_bytes(), &mut buffer, &mut tools).unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&buffer).unwrap();
    assert_eq!(reply["result"]["isError"], false);
    let mut content: serde_json::Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(content["elapsed_ms"].is_number());
    content["elapsed_ms"] = result["elapsed_ms"].clone();
    assert_eq!(content, result);
    assert_eq!(result["scanned"], 3);
    assert_eq!(result["skipped"], 2);
    for name in symbols {
        let single = tools
            .call("find_references", &json!({"query":name}))
            .unwrap();
        let lines: Vec<_> = single["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["line"].clone())
            .collect();
        assert_eq!(result["results"][0]["symbols"][name]["lines"], json!(lines));
    }
    for bad in [
        json!([]),
        json!(["same", "same"]),
        json!([""]),
        json!(["a b"]),
        json!([123]),
        json!([
            "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m"
        ]),
    ] {
        assert!(
            tools
                .call("trace_symbols", &json!({"symbols":bad}))
                .is_err()
        );
    }
}
