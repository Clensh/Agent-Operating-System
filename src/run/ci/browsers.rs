//! Explicit terminal check. Never load a project's Playwright during a plan.
use super::interruptible;
use anyhow::{Context, Result, ensure};
use std::{future::pending, path::Path, time::Duration};
use tokio::process::Command;

const DRIVER: &str = include_str!("../../../os/runtime/check-browsers.mjs");

pub(super) fn check(root: &Path, names: &[String]) -> Result<()> {
    ensure!(
        (1..=4).contains(&names.len())
            && names.iter().enumerate().all(|(i, name)| {
                matches!(
                    name.as_str(),
                    "chromium" | "chromium-full" | "firefox" | "webkit"
                ) && !names[..i].contains(name)
            }),
        "usage: aos ci browsers ENGINE [...] (chromium, chromium-full, firefox or webkit, once each)"
    );
    let mut node = Command::new("node");
    node.args(["--input-type=module", "--eval", DRIVER, "--"])
        .args(names);
    let limit = Duration::from_secs(5 + names.len() as u64 * 30);
    let value = interruptible(async {
        let output = crate::command::step(node, root, limit, pending()).await?;
        let report: serde_json::Value = serde_json::from_str(&output.stdout)
            .with_context(|| format!("invalid Playwright response ({})", output.reason))?;
        ensure!(report["ok"] == output.ok, "incomplete Playwright check");
        Ok(report)
    })?;
    println!("{value}");
    ensure!(value["ok"] == true, "Playwright check failed");
    Ok(())
}
