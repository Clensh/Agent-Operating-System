use super::super::{
    Plan, Step,
    admission::{DEFAULT_MIB, Target},
};
use super::{
    pools::Workers,
    report::Reporter,
    suite::Suite,
    toolchain::{Selected, Toolchain},
};
use crate::{
    jobs::{CHECKS, Task},
    project::{self, files},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub(super) const FILE: &str = ".aos/ci.json";
pub(super) const MAX_STEPS: usize = 128;
pub(super) const MAX_SCRATCH_MIB: u64 = 2048;
pub(super) const MAX_LANES: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    steps: Vec<Declaration>,
    parallelism: Option<usize>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    capacity_wait_ms: u64,
}

#[derive(Deserialize)]
struct Declaration {
    #[serde(default, deserialize_with = "provided")]
    toolchain: Option<Toolchain>,
    #[serde(default, deserialize_with = "provided")]
    worker_pool: Option<Workers>,
    #[serde(default, deserialize_with = "provided")]
    report: Option<Reporter>,
    suite: Option<Suite>,
    runner: Option<String>,
    prepare: Option<Preparation>,
    scratch_mib: Option<u64>,
    #[serde(default)]
    native_bytes: bool,
    #[serde(default)]
    node_compile_cache: bool,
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
    pub toolchain: Option<Selected>,
    pub worker_pool: Option<Workers>,
    pub report: Option<Reporter>,
    pub suite: Option<Suite>,
    pub prepare: Option<Preparation>,
    pub scratch_mib: Option<u64>,
    pub native_bytes: bool,
    pub node_compile_cache: bool,
    pub runner: Option<Task>,
    pub elastic: bool,
    pub target: Target,
    pub inputs: Vec<String>,
    pub estimate_ms: Option<u64>,
    pub observed_ms: Option<u64>,
}

impl Recipe {
    pub fn adaptive_pool(&self) -> bool {
        self.worker_pool.as_ref().is_some_and(|p| p.adaptive)
    }
}

pub(super) struct Pipeline {
    pub plan: Plan,
    pub capacity_wait_ms: u64,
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

pub(super) fn runner(name: &str) -> Result<Task> {
    CHECKS
        .iter()
        .find(|c| c.name.strip_prefix("test_") == Some(name))
        .map(|c| c.task)
        .with_context(|| format!("unknown CI runner {name}, see aos capabilities"))
}

// Omitting the field inherits the suite policy. Reject explicit nulls.
pub(super) fn provided<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    data: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(data).map(Some)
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
    pub fn load(root: &Path, queued: bool) -> Result<Self> {
        let source = read(root)?;
        let manifest: Manifest = serde_json::from_str(&source).context("invalid .aos/ci.json")?;
        ensure!(manifest.version == 1, "unsupported CI manifest version");
        ensure!(
            manifest.capacity_wait_ms <= 30_000,
            "capacity_wait_ms must be 0–30000"
        );
        let mut steps = Vec::new();
        let mut recipes = Vec::new();
        for mut decl in manifest.steps {
            let mut fields = decl.command;
            let runner = decl.runner.as_deref().map(runner).transpose()?;
            if decl.report.is_some() || decl.worker_pool.is_some() || decl.node_compile_cache {
                ensure!(
                    decl.suite.is_none() && decl.prepare.is_none() && runner.is_none(),
                    "report, worker_pool and node_compile_cache require a single argv test command"
                );
            }
            if decl.suite.is_some() {
                ensure!(
                    runner.is_none() && !fields.contains_key("argv") && decl.prepare.is_none(),
                    "suite cannot be combined with runner, argv or prepare"
                );
                // The graph uses a non-executable label for this internal step.
                fields.insert("argv".into(), json!(["suite"]));
            }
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
            let mut step: Step =
                serde_json::from_value(Value::Object(fields)).context("invalid CI step")?;
            ensure!(!matches!(step.id.as_str(), "." | ".."), "invalid step id");
            ensure!(
                !auto || step.cpu_millicores.is_none(),
                "auto threads cannot have a fractional CPU request"
            );
            let mut target = Target::build(MAX_LANES);
            if let Some(suite) = &decl.suite {
                // Bound estimates before calculating combined group reservations.
                step.validate()?;
                ensure!(
                    step.cpu_millicores.is_none(),
                    "suites need whole thread slots"
                );
                target = suite.validate(
                    &crate::run::under(root, step.cwd.as_deref())?,
                    step.memory_mib.unwrap_or(DEFAULT_MIB),
                    decl.scratch_mib.unwrap_or(0),
                )?;
            }
            if let Some(report) = decl.report {
                report.validate_argv(&step.argv)?;
            }
            if decl.node_compile_cache {
                super::node_cache::check(&step.argv, decl.scratch_mib)?;
            }
            if let Some(workers) = &mut decl.worker_pool {
                step.validate()?;
                target = workers.target(&mut step, decl.scratch_mib.unwrap_or(0))?;
            }
            let elastic = auto
                || decl.worker_pool.is_some()
                || (decl.suite.is_some() && step.threads.is_none())
                || (runner.is_some_and(|t| !Task::SCRIPTS.contains(&t))
                    && step.threads.is_none()
                    && step.cpu_millicores.is_none());
            if let Some(mib) = decl.scratch_mib {
                ensure!(
                    decl.prepare.is_none()
                        && (1..=MAX_SCRATCH_MIB).contains(&mib)
                        && mib < step.memory_mib.unwrap_or(DEFAULT_MIB),
                    "scratch_mib must fit inside the step's memory estimate and cannot be used with prepare"
                );
            }
            if let Some(ref build) = decl.prepare {
                ensure!(
                    decl.toolchain.is_none(),
                    "prepare uses its own pinned toolchain identity"
                );
                ensure!(!decl.native_bytes, "native_bytes is only for test steps");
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
            if !elastic {
                target = if decl.prepare.is_none() && decl.suite.is_none() {
                    Target::command()
                } else {
                    Target::build(1)
                };
            }
            // The durable worker may be sharing a small service with
            // other jobs. Charge the default even for a single command.
            // A foreground run can still opt into a smaller environment.
            if queued {
                step.memory_mib.get_or_insert(DEFAULT_MIB);
            }
            steps.push(step);
            recipes.push(Recipe {
                toolchain: decl.toolchain.map(Toolchain::select).transpose()?,
                worker_pool: decl.worker_pool,
                report: decl.report,
                suite: decl.suite,
                target,
                prepare: decl.prepare,
                scratch_mib: decl.scratch_mib,
                native_bytes: decl.native_bytes,
                node_compile_cache: decl.node_compile_cache,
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
            capacity_wait_ms: manifest.capacity_wait_ms,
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
