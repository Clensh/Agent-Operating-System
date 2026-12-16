use super::ci;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

#[test]
fn locate_the_exact_installed_test_sdk_from_any_workspace() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let prefix = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("release with spaces");
    let sdk = prefix.join("os/runtime/ci");
    let exe = prefix.join("bin/aos");
    let entry = dir.path().join("aos");
    fs::create_dir_all(&sdk).unwrap();
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::hard_link(env!("CARGO_BIN_EXE_aos"), &exe).unwrap_or_else(|_| {
        fs::copy(env!("CARGO_BIN_EXE_aos"), &exe).unwrap();
    });
    symlink(&exe, &entry).unwrap();
    let run = |args: &[&str], ok| {
        let out = Command::new(&entry)
            .current_dir(dir.path())
            .args(["ci", "sdk"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    };
    let object = sdk.join("aos_bytes.o");
    let header = sdk.join("aos_bytes.h");
    let library = sdk.join("libaos_bytes.so.1");
    for path in [&object, &header, &library] {
        fs::write(path, "example").unwrap();
    }
    assert_eq!(
        serde_json::from_str::<Value>(&run(&[], true)).unwrap(),
        json!({"abi":1,"symbol":"aos_compare_bytes_v1","include":sdk,"header":header,
            "object":object,"library":library})
    );
    for (flag, path) in [
        ("--include", &sdk),
        ("--library", &library),
        ("--object", &object),
    ] {
        assert_eq!(Path::new(&run(&[flag], true)), path);
    }
    for flags in [&["--object", "--library"][..], &["--include=."], &["../"]] {
        assert!(run(flags, false).is_empty());
    }
    let json_header = sdk.join("aos_json.h");
    let json_lib = sdk.join("libaos_json.so.1");
    assert!(run(&["--json-library"], false).is_empty());
    fs::write(&json_header, "example").unwrap();
    fs::write(&json_lib, "example").unwrap();
    let both = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(
        both["json"],
        json!({"abi":1,"header":json_header,"library":json_lib})
    );
    assert_eq!(Path::new(&run(&["--json-library"], true)), json_lib);
    let records = sdk.join("aos_records.h");
    assert!(run(&["--records-library"], false).is_empty());
    assert!(both.get("records").is_none());
    fs::write(&records, "example").unwrap();
    let info = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(
        info["records"],
        json!({"abi":1,"header":records,"library":json_lib})
    );
    assert_eq!(Path::new(&run(&["--records-library"], true)), json_lib);
    assert!(info.get("checks").is_none());
    let node = sdk.join("aos_checks.cjs");
    let types = sdk.join("aos_checks.d.cts");
    let python = sdk.join("aos_checks.py");
    let binding = sdk.join("checks.node");
    for path in [&node, &types, &python] {
        fs::write(path, "example").unwrap();
    }
    let checks = || serde_json::from_str::<Value>(&run(&[], true)).unwrap()["checks"].clone();
    assert!(checks().is_null());
    symlink(&object, &binding).unwrap();
    assert!(checks().is_null());
    fs::remove_file(&binding).unwrap();
    fs::write(&binding, "example").unwrap();
    assert_eq!(
        checks(),
        json!({"abi":1,"node":node,"typescript":types,"python":python})
    );
    fs::remove_file(&records).unwrap();
    assert!(checks().is_null());
    symlink(&object, &records).unwrap();
    assert!(run(&["--records-library"], false).is_empty());
    fs::remove_file(&json_lib).unwrap();
    symlink(&object, &json_lib).unwrap();
    assert!(run(&["--json-library"], false).is_empty());
    assert!(
        serde_json::from_str::<Value>(&run(&[], true))
            .unwrap()
            .get("json")
            .is_none()
    );
    let python = sdk.join("aos_bytes.py");
    assert!(info.get("reduce").is_none());
    assert!(info.get("byte_search").is_none());
    assert!(info.get("byte_batch").is_none());
    fs::write(&python, "example").unwrap();
    let pre = sdk.join("preload.cjs");
    let kernel = sdk.join("bytes.wasm");
    assert!(run(&["--node-preload"], false).is_empty());
    fs::write(&pre, "example").unwrap();
    fs::write(sdk.join("byte-callback.cjs"), "example").unwrap();
    assert!(run(&["--node-preload"], false).is_empty());
    fs::write(&kernel, "example").unwrap();
    assert!(run(&["--node-preload"], false).is_empty());
    fs::write(sdk.join("byte-kernel.cjs"), "example").unwrap();
    assert_eq!(Path::new(&run(&["--node-preload"], true)), pre);
    let loaded = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(loaded["node_preload"], pre.to_str().unwrap());
    // Node resolves a linked package directory before checking __filename.
    // The automatic preload and explicit SDK must select the same package.
    let shared = prefix.join("shared sdk");
    fs::rename(&sdk, &shared).unwrap();
    symlink(&shared, &sdk).unwrap();
    assert_eq!(
        Path::new(&run(&["--node-preload"], true)),
        shared.join("preload.cjs")
    );
    assert_eq!(Path::new(&run(&["--include"], true)), shared);
    fs::remove_file(&sdk).unwrap();
    fs::rename(&shared, &sdk).unwrap();
    assert_eq!(
        loaded["byte_search"],
        json!({"first_in":16,"first_out":17,"last_in":18,"last_out":19,
                "argument":"lo << 8 | hi","index_base":1,"absent":0})
    );
    assert_eq!(
        loaded["reduce"],
        json!({"abi":1,"symbol":"aos_reduce_bytes_v1","python":python})
    );
    assert!(loaded.get("byte_batch").is_none());
    let node_batch = sdk.join("aos_bytes.cjs");
    fs::write(&node_batch, "example").unwrap();
    let batch = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(
        batch["byte_batch"],
        json!({"abi":1,"symbol":"aos_reduce_many_v1","max_operations":32,"node":node_batch})
    );
    assert!(batch.get("byte_set").is_none());
    fs::write(&header, "uint64_t aos_classify_bytes_v1(void);").unwrap();
    let single = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(single["byte_set"]["symbol"], "aos_classify_bytes_v1");
    assert!(single["byte_set"].get("batch_symbol").is_none());
    assert!(single.get("byte_program").is_none());
    let ts_batch = sdk.join("aos_bytes.d.cts");
    assert!(batch.get("byte_typescript").is_none());
    fs::write(&ts_batch, "example").unwrap();
    fs::write(&header, include_bytes!("../../os/runtime/ci/aos_bytes.h")).unwrap();
    let sets = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(sets["byte_typescript"], json!(ts_batch));
    assert_eq!(
        sets["byte_program"],
        json!({"abi":1,"symbol":"aos_check_many_v1","record_bytes":33,
          "set_flag":128,"argument":"u32_le","max_operations":32})
    );
    fs::remove_file(&ts_batch).unwrap();
    symlink(&object, &ts_batch).unwrap();
    let alias = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert!(alias.get("byte_typescript").is_none());
    assert_eq!(
        sets["byte_set"],
        json!({"abi":1,"symbol":"aos_classify_bytes_v1","mask_bytes":32,"count":4,
            "batch_symbol":"aos_classify_many_v1","record_bytes":33,"max_operations":32,
            "first_in":16,"first_out":17,"last_in":18,"last_out":19,"index_base":1,"absent":0})
    );
    fs::remove_file(&kernel).unwrap();
    symlink(&object, &kernel).unwrap();
    assert!(run(&["--node-preload"], false).is_empty());
    fs::remove_file(&library).unwrap();
    assert!(run(&[], false).is_empty());
    symlink(&object, library).unwrap();
    assert!(run(&["--library"], false).is_empty());
}

#[test]
fn native_byte_adapters_require_explicit_test_step_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let body = json!({"id":"group","native_bytes":true,
        "suite":{"case_memory_mib":8,"cases":[{"id":"plain","argv":["sh","-ec","printf 'ordinary'"]}]}});
    let direct =
        json!({"id":"direct","argv":["sh","-ec","test -z \"$AOS_BYTES_SDK\""],"after":["group"]});
    ci::write(root, json!({"version":1,"steps":[body,direct]}));
    let plan = ci::invoke(root, &["plan"], true);
    assert_eq!(plan["steps"][0]["native_bytes"], true);
    let result = ci::invoke(root, &["run", "--fresh"], true);
    assert!(result["steps"][0]["native_bytes"]["sdk"].is_boolean());
    assert_eq!(result["steps"][0]["native_bytes"]["node_preloads"], 0);
    assert!(result["steps"][1].get("native_bytes").is_none());
    for bad in [Value::Null, json!("false"), json!(1)] {
        let mut step = body.clone();
        step["native_bytes"] = bad;
        ci::write(root, json!({"version":1,"steps":[step]}));
        ci::invoke(root, &["plan"], false);
    }
}

#[test]
fn nested_ci_never_inherits_a_parent_steps_byte_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cases = json!([{"id":"check","argv":["sh","-ec",
        r#"test "$AOS_BYTES_SDK" != "outside" && test -s "$AOS_FIXTURE""#]}]);
    fs::write(root.join("cases.json"), cases.to_string()).unwrap();
    ci::write(
        root,
        json!({"version":1,"steps":[{"id":"step","native_bytes":true,
        "suite":{"case_memory_mib":8,
            "discover":["sh","-ec",r#"test -z "$AOS_BYTES_SDK"; cat cases.json"#],
            "fixture":{"argv":["sh","-ec",
                r#"test -z "$AOS_BYTES_SDK"; echo ready > "$AOS_FIXTURE""#],"max_mib":1}
        }}]}),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .env("AOS_CONFIG", root.join("config"))
        .env("XDG_CACHE_HOME", cache.path())
        .env("AOS_BYTES_SDK", "outside")
        .args(["ci", "run", "--fresh"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
