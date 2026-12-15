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
    fs::remove_file(&records).unwrap();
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
    fs::write(&python, "example").unwrap();
    let pre = sdk.join("preload.cjs");
    let kernel = sdk.join("bytes.wasm");
    assert!(run(&["--node-preload"], false).is_empty());
    fs::write(&pre, "example").unwrap();
    fs::write(sdk.join("byte-callback.cjs"), "example").unwrap();
    assert!(run(&["--node-preload"], false).is_empty());
    fs::write(&kernel, "example").unwrap();
    assert_eq!(Path::new(&run(&["--node-preload"], true)), pre);
    let loaded = serde_json::from_str::<Value>(&run(&[], true)).unwrap();
    assert_eq!(loaded["node_preload"], pre.to_str().unwrap());
    assert_eq!(
        loaded["reduce"],
        json!({"abi":1,"symbol":"aos_reduce_bytes_v1","python":python})
    );
    fs::remove_file(&kernel).unwrap();
    symlink(&object, &kernel).unwrap();
    assert!(run(&["--node-preload"], false).is_empty());
    fs::remove_file(&library).unwrap();
    assert!(run(&[], false).is_empty());
    symlink(&object, library).unwrap();
    assert!(run(&["--library"], false).is_empty());
}
