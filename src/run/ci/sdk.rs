//! Resolve one release, even if the current version changes during a build.
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::env;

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
        [&header, &object, &library].iter().all(|p| p
            .symlink_metadata()
            .is_ok_and(|f| f.is_file() && f.len() > 0)),
        "missing byte comparison SDK, use the complete Agent OS Linux release"
    );
    let path = match options {
        [] => {
            println!(
                "{}",
                json!({"abi":1,"symbol":"aos_compare_bytes_v1",
                "include":sdk,"header":header,"object":object,"library":library})
            );
            return Ok(());
        }
        [flag] if flag == "--library" => library,
        [flag] if flag == "--object" => object,
        [flag] if flag == "--include" => sdk,
        _ => bail!("expected aos ci sdk [--include | --object | --library]"),
    };
    println!("{}", path.to_str().context("SDK requires a UTF-8 path")?);
    Ok(())
}
