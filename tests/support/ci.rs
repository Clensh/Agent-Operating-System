use serde_json::Value;
use std::{fs, path::Path, process::Command};
pub fn invoke(root: &Path, args: &[&str], ok: bool) -> Value {
    with_cache(root, &root.join(".cache"), args, ok)
}

pub fn with_cache(root: &Path, cache: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .env("AOS_CONFIG", root.join("config"))
        .env("XDG_CACHE_HOME", cache)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("ci")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), ok, "{args:?} {output:?}");
    if !ok && output.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

pub fn write(root: &Path, value: Value) {
    fs::create_dir_all(root.join(".aos")).unwrap();
    fs::write(root.join(".aos/ci.json"), value.to_string()).unwrap();
}
