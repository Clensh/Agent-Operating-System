use super::super::{Plan, Step};
use crate::{
    jobs::{CHECKS, ProjectChecks, Task},
    project::{self, files},
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

pub(super) const FILE: &str = ".aos/ci.json";
pub(super) const MAX_STEPS: usize = 128;
pub(super) const MAX_LANES: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    steps: Vec<Declaration>,
    parallelism: Option<usize>,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
struct Declaration {
    runner: Option<String>,
    prepare: Option<Preparation>,
    scratch_mib: Option<u64>,
    inputs: Option<Vec<String>>,
    estimate_ms: Option<u64>,
    #[serde(flatten)]
    command: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preparation {
    pub sources: Vec<String>,
    pub toolchain: String,
}

pub(super) const ARTIFACT: &str = "@artifact:";

pub(super) struct Recipe {
    pub prepare: Option<Preparation>,
    pub scratch_mib: Option<u64>,
    pub runner: Option<Task>,
    pub elastic: bool,
    pub inputs: Vec<String>,
    pub estimate_ms: Option<u64>,
    pub observed_ms: Option<u64>,
}

pub(super) struct Pipeline {
    pub plan: Plan,
    pub recipes: Vec<Recipe>,
    pub hash: String,
    pub deps: Vec<Vec<usize>>,
}

pub(super) fn read(root: &Path) -> Result<String> {
    let source = project::read_text(&files::directory(root)?, FILE)
        .context("cannot read .aos/ci.json at the project root, see aos ci init")?;
    ensure!(source.len() <= 256 * 1024, "CI manifest exceeds 256 KiB");
    Ok(source)
}

fn runner(name: &str) -> Result<Task> {
    CHECKS
        .iter()
        .find(|c| c.name.strip_prefix("test_") == Some(name))
        .map(|c| c.task)
        .with_context(|| format!("unknown CI runner {name}, see aos capabilities"))
}

fn validate_paths(inputs: &[String]) -> Result<()> {
    ensure!((1..=256).contains(&inputs.len()), "expected 1–256 inputs");
    for path in inputs {
        ensure!(
            project::visible_path(path) && !path.contains(['*', '?', '[', ']']),
            "inputs must be literal project paths"
        );
    }
    Ok(())
}

impl Pipeline {
    pub fn load(root: &Path) -> Result<Self> {
        let source = read(root)?;
        let manifest: Manifest = serde_json::from_str(&source).context("invalid .aos/ci.json")?;
        ensure!(manifest.version == 1, "unsupported CI manifest version");
        let mut steps = Vec::new();
        let mut recipes = Vec::new();
        for decl in manifest.steps {
            let mut fields = decl.command;
            let runner = decl.runner.as_deref().map(runner).transpose()?;
            if let Some(task) = runner {
                ensure!(
                    !fields.contains_key("argv"),
                    "specify one of runner or argv"
                );
                fields.insert("argv".into(), json!([task.name()]));
            }
            if let Some(inputs) = decl.inputs.as_deref() {
                validate_paths(inputs)?;
            }
            if let Some(ms) = decl.estimate_ms {
                ensure!(
                    (1..=super::MAX_TEST_MS).contains(&ms),
                    "invalid duration estimate"
                );
            }
            let auto = fields.get("threads").is_some_and(|v| v == "auto");
            if auto {
                fields.remove("threads");
            }
            let step: Step =
                serde_json::from_value(Value::Object(fields)).context("invalid CI step")?;
            ensure!(!matches!(step.id.as_str(), "." | ".."), "invalid step id");
            ensure!(
                !auto || step.cpu_millicores.is_none(),
                "auto threads cannot have a fractional CPU request"
            );
            let elastic = auto
                || (runner.is_some_and(|t| !Task::SCRIPTS.contains(&t))
                    && step.threads.is_none()
                    && step.cpu_millicores.is_none());
            if let Some(mib) = decl.scratch_mib {
                ensure!(
                    decl.prepare.is_none()
                        && (1..=2048).contains(&mib)
                        && mib < step.memory_mib.unwrap_or(128),
                    "scratch_mib must fit inside the step's memory estimate and cannot be used with prepare"
                );
            }
            if let Some(ref build) = decl.prepare {
                ensure!(
                    runner.is_none() && !elastic && step.cwd.is_none() && step.after.is_empty(),
                    "prepare expects an independent argv step at the project root with fixed thread count"
                );
                validate_paths(&build.sources)?;
                ensure!(
                    (1..=256).contains(&build.toolchain.len())
                        && !build.toolchain.chars().any(char::is_control),
                    "give the build a toolchain ID covering its SDK and external dependencies"
                );
                ensure!(
                    build.sources.iter().all(|p| !matches!(
                        p.split('/').next(),
                        Some("artifact" | ".aos" | ".home" | ".tmp")
                    )),
                    "reserved build input"
                );
                if let Some(paths) = &decl.inputs {
                    ensure!(
                        build
                            .sources
                            .iter()
                            .all(|p| paths.iter().any(|d| Path::new(p).starts_with(d))),
                        "declared inputs must cover all prepared sources"
                    );
                }
            }
            steps.push(step);
            recipes.push(Recipe {
                prepare: decl.prepare,
                scratch_mib: decl.scratch_mib,
                runner,
                elastic,
                inputs: decl.inputs.unwrap_or_default(),
                estimate_ms: decl.estimate_ms,
                observed_ms: None,
            });
        }
        let plan = Plan {
            steps,
            parallelism: Some(manifest.parallelism.unwrap_or(MAX_LANES)),
            timeout_ms: Some(manifest.timeout_ms.unwrap_or(super::DEFAULT_TEST_MS)),
        };
        let deps = plan.validate_limits(root, MAX_STEPS, MAX_LANES, super::MAX_TEST_MS)?;
        for (i, s) in plan.steps.iter().enumerate() {
            for id in s.argv.iter().filter_map(|a| a.strip_prefix(ARTIFACT)) {
                ensure!(
                    deps[i]
                        .iter()
                        .any(|&p| plan.steps[p].id == id && recipes[p].prepare.is_some()),
                    "artifact requires a direct prepared dependency"
                );
            }
        }
        Ok(Self {
            plan,
            recipes,
            deps,
            hash: files::digest(&source),
        })
    }

    /// Retain a dependency-closed subset in declaration order.
    pub fn retain(&mut self, keep: &[bool]) {
        let mut remap = vec![0; keep.len()];
        let mut next = 0;
        for (i, &selected) in keep.iter().enumerate() {
            if selected {
                remap[i] = next;
                next += 1;
            }
        }
        fn filter<T>(items: &mut Vec<T>, keep: &[bool]) {
            let mut flags = keep.iter();
            items.retain(|_| *flags.next().expect("parallel arrays"));
        }
        filter(&mut self.plan.steps, keep);
        filter(&mut self.recipes, keep);
        filter(&mut self.deps, keep);
        for p in self.deps.iter_mut().flatten() {
            *p = remap[*p];
        }
    }
}

pub(super) fn init(root: &Path, names: &[String]) -> Result<Value> {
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
            let task = runner(name)?;
            ensure!(!tasks.contains(&task), "duplicate runner");
            tasks.push(task);
        }
    }
    ensure!(
        !tasks.is_empty(),
        "no runners detected, use aos ci init RUNNER [RUNNER ...] or add an argv step"
    );
    let steps: Vec<_> = tasks
        .into_iter()
        .map(|t| {
            let name = t.name().trim_start_matches("test_");
            json!({"id":name,"runner":name})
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
