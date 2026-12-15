//! Resolve one release, even if the current version changes during a build.
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{env, path::Path};

fn regular(file: &Path) -> bool {
    file.symlink_metadata()
        .is_ok_and(|f| f.is_file() && f.len() > 0)
}

pub(super) fn show(options: &[String]) -> Result<()> {
    let exe = env::current_exe()?.canonicalize()?;
    let sdk = exe
        .parent()
        .and_then(|bin| bin.parent())
        .context("unable to locate release")?
        .join("os/runtime/ci");
    let header = sdk.join("aos_bytes.h");
    let object = sdk.join("aos_bytes.o");
    let library = sdk.join("libaos_bytes.so.1");
    ensure!(
        [&header, &object, &library].iter().all(|p| regular(p)),
        "missing byte comparison SDK, use the complete Agent OS Linux release"
    );
    let json_header = sdk.join("aos_json.h");
    let json_library = sdk.join("libaos_json.so.1");
    let has_json = regular(&json_header) && regular(&json_library);
    let path = match options {
        [] => {
            let mut info = json!({"abi":1,"symbol":"aos_compare_bytes_v1",
                "include":sdk,"header":header,"object":object,"library":library});
            if has_json {
                info["json"] = json!({"abi":1,"header":json_header,"library":json_library});
            }
            println!("{info}");
            return Ok(());
        }
        [flag] if flag == "--json-library" => {
            ensure!(has_json, "missing JSON comparison SDK");
            json_library
        }
        [flag] if flag == "--library" => library,
        [flag] if flag == "--object" => object,
        [flag] if flag == "--include" => sdk,
        _ => bail!("expected aos ci sdk [--include | --object | --library | --json-library]"),
    };
    println!("{}", path.to_str().context("SDK requires a UTF-8 path")?);
    Ok(())
}
