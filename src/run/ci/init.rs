//! Detect installed project conventions without running any project code.
use super::{manifest::MAX_SCRATCH_MIB, toolchain::Toolchain};
use crate::{
    jobs::{CHECKS, ProjectChecks, Task},
    project::files,
    run::admission::DEFAULT_MIB,
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

pub(super) fn init(root: &Path, args: &[String]) -> Result<Value> {
    let mut names = Vec::new();
    let mut scratch = None;
    let mut toolchain = None;
    let mut options = args.iter();
    while let Some(name) = options.next() {
        if name == "--toolchain" {
            ensure!(toolchain.is_none(), "duplicate --toolchain");
            let value = options.next().context("missing --toolchain name")?;
            toolchain = Some(Toolchain::parse(value)?);
        } else if name == "--scratch-mib" {
            ensure!(scratch.is_none(), "duplicate --scratch-mib");
            scratch = Some(
                options
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|mib| (1..=MAX_SCRATCH_MIB).contains(mib))
                    .context("expected --scratch-mib 1–2048")?,
            );
        } else {
            names.push(name);
        }
    }
    let project = ProjectChecks::new(root);
    let mut tasks = Vec::new();
    if names.is_empty() {
        for check in CHECKS {
            if project.detects(check) {
                tasks.push(check.task);
            }
        }
        // Make often wraps the same language tests. Do not start it as a
        // concurrent second writer unless the user selects it explicitly.
        if tasks.len() > 1 {
            tasks.retain(|t| *t != Task::TestMake);
        }
        let mentions = |file: &str, name: &str| {
            files::directory(root)
                .and_then(|d| files::read_text(&d, file))
                .is_ok_and(|s| s.contains(name))
        };
        if tasks.contains(&Task::TestPytest) && tasks.contains(&Task::TestPython) {
            let pytest = root.join("pytest.ini").is_file()
                || root.join("conftest.py").is_file()
                || root.join("tests/conftest.py").is_file()
                || ["pyproject.toml", "setup.cfg", "requirements.txt"]
                    .iter()
                    .any(|name| mentions(name, "pytest"));
            let skip = if pytest {
                Task::TestPython
            } else {
                Task::TestPytest
            };
            tasks.retain(|t| *t != skip);
        }
        if tasks.contains(&Task::TestNpm) && tasks.contains(&Task::TestNode) {
            let script = files::directory(root)
                .and_then(|d| files::read_text(&d, "package.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .is_some_and(|p| p["scripts"]["test"].is_string());
            let skip = if script {
                Task::TestNode
            } else {
                Task::TestNpm
            };
            tasks.retain(|t| *t != skip);
        }
    } else {
        for name in names {
            let task = super::manifest::runner(name)?;
            ensure!(!tasks.contains(&task), "duplicate runner");
            tasks.push(task);
        }
    }
    ensure!(
        !tasks.is_empty(),
        "no runners detected, use aos ci init RUNNER [RUNNER ...] or add an argv step"
    );
    if let Some(selected) = toolchain {
        ensure!(
            tasks.iter().any(|&t| selected.applies_to(t)),
            "no matching runner for --toolchain. Select npm or node"
        );
    }
    let steps: Vec<_> = tasks
        .into_iter()
        .map(|t| {
            let name = t.name().trim_start_matches("test_");
            let mut step = json!({"id":name,"runner":name});
            if let Some(selection) = toolchain.filter(|selection| selection.applies_to(t)) {
                step["toolchain"] = json!(selection);
            }
            if let Some(mib) = scratch {
                // Add scratch to the ordinary step reservation so temporary
                // files cannot silently spend the test process's budget.
                step["memory_mib"] = json!(DEFAULT_MIB + mib);
                step["scratch_mib"] = json!(mib);
            }
            step
        })
        .collect();
    let value = json!({"version":1,"steps":steps});
    // Anchor both operations to open directories. A concurrent rename or
    // replacement with a symlink must never redirect init outside the project.
    let project = files::directory(root)?;
    if let Err(e) = mkdirat(&project, ".aos", Mode::from_bits_truncate(0o755))
        && e != rustix::io::Errno::EXIST
    {
        return Err(e.into());
    }
    let folder =
        files::open_relative(&project, ".aos", true).context("expected .aos to be a directory")?;
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut file = fs::File::from(
        openat(&folder, "ci.json", flags, Mode::from_bits_truncate(0o644))
            .context("cannot create .aos/ci.json without overwriting existing files")?,
    );
    writeln!(file, "{}", serde_json::to_string_pretty(&value)?)?;
    Ok(value)
}
