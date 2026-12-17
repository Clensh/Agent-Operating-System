//! Fresh per-command V8 bytecode storage. A test runner may start many
//! children. They can reuse compiled modules without sharing live JS state.
use super::scratch::Scratch;
use anyhow::{Context, Result, ensure};
use std::{fs::DirBuilder, os::unix::fs::DirBuilderExt, path::PathBuf};

pub(super) fn check(argv: &[String], scratch: Option<u64>) -> Result<()> {
    ensure!(
        scratch.is_some(),
        "node_compile_cache needs scratch_mib for the private cache and test temporary files"
    );
    for key in [
        "NODE_V8_COVERAGE",
        "NODE_INSPECT_RESUME_ON_START",
        "NODE_OPTIONS",
        "NODE_COMPILE_CACHE",
        "NODE_DISABLE_COMPILE_CACHE",
        "NODE_COMPILE_CACHE_PORTABLE",
        "NODE_COMPILE_CACHE_READONLY",
        "NYC_CONFIG",
        "VITEST_COVERAGE",
    ] {
        ensure!(
            std::env::var_os(key).is_none(),
            "node_compile_cache conflicts with {key}. Remove the step option to preserve the existing configuration"
        );
    }
    // A project may also enable instrumentation inside a script. Only the
    // project owner can tell whether a command is suitable for the opt-in.
    ensure!(
        !argv.iter().any(|arg| {
            let v = arg.to_ascii_lowercase();
            let option = super::argument::node_option(&v);
            v.contains("coverage")
                || ["--inspect", "--prof", "--cpu-prof", "--heap-prof"]
                    .iter()
                    .any(|flag| option.starts_with(flag))
        }),
        "use node_compile_cache only on uninstrumented commands"
    );
    Ok(())
}

pub(super) fn create(scratch: Option<&Scratch<'_>>) -> Result<PathBuf> {
    let path = scratch
        .context("missing test workspace")?
        .path()
        .join("node-compile");
    DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .context("cannot create private Node compile cache")?;
    Ok(path)
}
