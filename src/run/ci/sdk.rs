//! Resolve one release, even if the current version changes during a build.
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    cell::Cell,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};
use tokio::process::Command;

fn regular(file: &Path) -> bool {
    file.symlink_metadata()
        .is_ok_and(|f| f.is_file() && f.len() > 0)
}

fn directory() -> Result<PathBuf> {
    let exe = env::current_exe()?.canonicalize()?;
    // Node compares the preload with its resolved filename. Pin the
    // entire directory once while retaining the individual file checks.
    exe.parent()
        .and_then(|bin| bin.parent())
        .context("unable to locate release")?
        .join("os/runtime/ci")
        .canonicalize()
        .context("unable to locate release SDK")
}

fn preload(dir: &Path) -> Option<PathBuf> {
    [
        "preload.cjs",
        "byte-callback.cjs",
        "byte-kernel.cjs",
        "bytes.wasm",
    ]
    .iter()
    .all(|file| regular(&dir.join(file)))
    .then(|| dir.join("preload.cjs"))
}

fn uninstrumented(args: &[impl AsRef<OsStr>]) -> bool {
    ![
        "NODE_OPTIONS",
        "NODE_V8_COVERAGE",
        "NYC_CONFIG",
        "NODE_INSPECT_RESUME_ON_START",
    ]
    .iter()
    .any(|k| env::var_os(k).is_some_and(|s| !s.is_empty()))
        && !args.iter().any(|arg| {
            // Unknown argument bytes go to the original runtime unchanged.
            let Some(arg) = arg.as_ref().to_str() else {
                return true;
            };
            let option = arg.split('=').next().unwrap_or_default();
            // Node also accepts underscores in long option names.
            let normalized;
            let option = if option.starts_with("--") && option.contains('_') {
                normalized = option.replace('_', "-");
                normalized.as_str()
            } else {
                option
            };
            option.starts_with("-r")
                || option.starts_with("--inspect")
                || matches!(
                    option,
                    "--require"
                        | "--import"
                        | "--loader"
                        | "--experimental-loader"
                        | "--env-file"
                        | "--env-file-if-exists"
                        | "--permission"
                        | "--experimental-permission"
                        | "--prof"
                        | "--cpu-prof"
                        | "--heap-prof"
                        | "--test-coverage"
                        | "--experimental-test-coverage"
                        | "--jitless"
                        | "--frozen-intrinsics"
                )
        })
}

/// Scoped to the step. Never modify NODE_OPTIONS, discovery or the fixture
/// producer. A source build without an installed SDK still runs every test.
pub(super) struct Bytes {
    enabled: bool,
    dir: Option<PathBuf>,
    node: Option<PathBuf>,
    preloads: Cell<usize>,
}

impl Bytes {
    pub fn new(enabled: bool) -> Self {
        let dir = enabled
            .then(|| directory().ok())
            .flatten()
            .filter(|d| regular(&d.join("libaos_bytes.so.1")) && regular(&d.join("aos_bytes.h")));
        let node = dir.as_deref().and_then(preload);
        Self {
            enabled,
            dir,
            node,
            preloads: Cell::new(0),
        }
    }

    pub fn program<A: AsRef<OsStr>>(&self, exe: impl AsRef<OsStr>, args: &[A]) -> Command {
        let exe = exe.as_ref();
        let mut cmd = Command::new(exe);
        if let Some(loader) = &self.node
            && (exe == "node" || exe == "nodejs")
            && uninstrumented(args)
        {
            cmd.arg("--require").arg(loader);
            self.preloads.set(self.preloads.get() + 1);
        }
        cmd
    }

    pub fn apply(&self, cmd: &mut Command) {
        if let Some(dir) = &self.dir {
            cmd.env("AOS_BYTES_SDK", dir);
        }
    }

    pub fn report(&self, page: &mut serde_json::Value) {
        if self.enabled {
            // A preload is a request. Only the in-process adapter sees hits.
            page["native_bytes"] =
                json!({"sdk":self.dir.is_some(),"node_preloads":self.preloads.get()});
        }
    }
}

// Both wrappers use the same release's JSON and record library.
// Advertising a partial installation would give tests a broken import.
fn checks(sdk: &Path) -> Option<serde_json::Value> {
    let node = sdk.join("aos_checks.cjs");
    let types = sdk.join("aos_checks.d.cts");
    let python = sdk.join("aos_checks.py");
    [&node, &types, &python, &sdk.join("checks.node")]
        .into_iter()
        .all(|p| regular(p))
        .then(|| json!({"abi":1,"node":node,"typescript":types,"python":python}))
}

pub(super) fn show(options: &[String]) -> Result<()> {
    let sdk = directory()?;
    let header = sdk.join("aos_bytes.h");
    let object = sdk.join("aos_bytes.o");
    let library = sdk.join("libaos_bytes.so.1");
    ensure!(
        [&header, &object, &library].iter().all(|p| regular(p)),
        "missing byte comparison SDK, use the complete Agent OS Linux release"
    );
    let json_header = sdk.join("aos_json.h");
    let json_library = sdk.join("libaos_json.so.1");
    // Keep the original shared object name for existing clients. Both
    // structured checks share one copy of the runtime and handle table.
    let records_header = sdk.join("aos_records.h");
    let has_json = regular(&json_header) && regular(&json_library);
    let has_records = has_json && regular(&records_header);
    let node = preload(&sdk);
    let path = match options {
        [] => {
            let mut info = json!({"abi":1,"symbol":"aos_compare_bytes_v1",
                "include":sdk,"header":header,"object":object,"library":library});
            if has_json {
                info["json"] = json!({"abi":1,"header":json_header,"library":json_library});
            }
            if has_records {
                info["records"] = json!({"abi":1,"header":records_header,"library":json_library});
                if let Some(paths) = checks(&sdk) {
                    info["checks"] = paths;
                }
            }
            let python = sdk.join("aos_bytes.py");
            if regular(&python) {
                info["reduce"] = json!({"abi":1,"symbol":"aos_reduce_bytes_v1","python":python});
                info["byte_search"] = json!({"first_in":16,"first_out":17,"last_in":18,"last_out":19,
                "argument":"lo << 8 | hi","index_base":1,"absent":0});
            }
            if let Ok(api) = std::fs::read_to_string(&header)
                && api.contains("aos_classify_bytes_v1(")
            {
                info["byte_set"] = json!({"abi":1,"symbol":"aos_classify_bytes_v1",
                    "mask_bytes":32,"count":4,"first_in":16,"first_out":17,
                    "last_in":18,"last_out":19,"index_base":1,"absent":0});
                if api.contains("aos_classify_many_v1(") {
                    let sets = &mut info["byte_set"];
                    sets["batch_symbol"] = json!("aos_classify_many_v1");
                    sets["record_bytes"] = json!(33);
                    sets["max_operations"] = json!(crate::command::MAX_BYTE_CHECKS);
                }
                if api.contains("aos_check_many_v1(") {
                    info["byte_program"] = json!({"abi":1,"symbol":"aos_check_many_v1",
                        "record_bytes":33,"set_flag":128,"argument":"u32_le",
                        "max_operations":crate::command::MAX_BYTE_CHECKS});
                }
            }
            let batch = sdk.join("aos_bytes.cjs");
            if regular(&batch) && regular(&sdk.join("byte-kernel.cjs")) {
                info["byte_batch"] = json!({"abi":1,"symbol":"aos_reduce_many_v1",
                    "max_operations":crate::command::MAX_BYTE_CHECKS, "node":batch});
                // Keep the existing batch descriptor intact for older clients.
                let types = sdk.join("aos_bytes.d.cts");
                if regular(&types) {
                    info["byte_typescript"] = json!(types);
                }
            }
            if let Some(file) = node {
                info["node_preload"] = json!(file);
            }
            println!("{info}");
            return Ok(());
        }
        [flag] if flag == "--json-library" => {
            ensure!(has_json, "missing JSON comparison SDK");
            json_library
        }
        [flag] if flag == "--records-library" => {
            ensure!(has_records, "missing record comparison SDK");
            json_library
        }
        [flag] if flag == "--node-preload" => node.context("missing Node byte adapter")?,
        [flag] if flag == "--library" => library,
        [flag] if flag == "--object" => object,
        [flag] if flag == "--include" => sdk,
        _ => bail!(
            "expected aos ci sdk [--include | --object | --library | --json-library | --records-library | --node-preload]"
        ),
    };
    println!("{}", path.to_str().context("SDK requires a UTF-8 path")?);
    Ok(())
}
