//! Dependency-aware multi-command execution. This is a local terminal command,
//! never a remote shell endpoint or a read-only model tool.
mod admission;
pub mod ci;
mod recovery;
mod schedule;
use crate::{command, system::Budget};
use admission::Pool;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    future::pending,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    process::Command,
    signal::unix::{SignalKind, signal},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    steps: Vec<Step>,
    parallelism: Option<usize>,
    timeout_ms: Option<u64>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    id: String,
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    #[serde(default)]
    after: Vec<String>,
    threads: Option<usize>,
    cpu_millicores: Option<usize>,
    // Only the CI worker_pool declaration can reserve descendant tasks.
    #[serde(skip)]
    worker_tasks: Option<std::num::NonZeroU32>,
    #[serde(skip)]
    coordinator_tasks: u32,
    // Set only from an opted-in pool's previous successful timing.
    #[serde(skip)]
    worker_share: Option<usize>,
    memory_mib: Option<u64>,
    exclusive: Option<String>,
    timeout_ms: Option<u64>,
}

pub(crate) fn hint_threads(cmd: &mut Command, n: usize) {
    Step::thread_env(cmd, n);
}

fn valid_argv(argv: &[String]) -> bool {
    !argv.is_empty()
        && !argv[0].is_empty()
        && argv.len() <= 256
        && argv.iter().all(|arg| !arg.contains('\0'))
}

fn under(root: &Path, cwd: Option<&Path>) -> Result<PathBuf> {
    let Some(cwd) = cwd else {
        return Ok(root.to_owned());
    };
    ensure!(cwd.is_relative(), "cwd must be a relative directory");
    let dir = root
        .join(cwd)
        .canonicalize()
        .context("step directory unavailable")?;
    ensure!(
        dir.is_dir() && dir.starts_with(root),
        "cwd outside working directory"
    );
    Ok(dir)
}

impl Plan {
    // All steps are validated before the first process can start. Requiring
    // earlier IDs makes cycles impossible and keeps failure propagation linear.
    fn validate(&self, root: &Path) -> Result<Vec<Vec<usize>>> {
        self.validate_limits(root, 24, 8, 1_200_000)
    }
    fn validate_limits(
        &self,
        root: &Path,
        steps: usize,
        lanes: usize,
        max_ms: u64,
    ) -> Result<Vec<Vec<usize>>> {
        ensure!(
            (1..=steps).contains(&self.steps.len()),
            "expected 1–{steps} steps"
        );
        ensure!(
            (1..=max_ms).contains(&self.timeout_ms.unwrap_or(120000)),
            "invalid plan timeout"
        );
        ensure!(
            (1..=lanes).contains(&self.parallelism.unwrap_or(1)),
            "parallelism must be 1–{lanes}"
        );
        let mut deps = Vec::new();
        for (i, s) in self.steps.iter().enumerate() {
            s.validate()?;
            let previous = &self.steps[..i];
            ensure!(!previous.iter().any(|p| p.id == s.id), "duplicate step id");
            ensure!(valid_argv(&s.argv), "invalid argv for {}", s.id);
            ensure!(
                (1..=max_ms).contains(&s.timeout_ms.unwrap_or(1)),
                "invalid step timeout"
            );
            under(root, s.cwd.as_deref())?;
            deps.push(
                s.after
                    .iter()
                    .map(|name| {
                        previous
                            .iter()
                            .position(|p| &p.id == name)
                            .context("after must reference an earlier step")
                    })
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        Ok(deps)
    }
}

async fn execute(root: &Path, s: &Step, deadline: Instant) -> Result<Value> {
    let dir = under(root, s.cwd.as_deref())?;
    let mut cmd = Command::new(&s.argv[0]);
    cmd.args(&s.argv[1..]);
    s.hint_threads(&mut cmd);
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .context("Plan deadline reached")?;
    let limit = Duration::from_millis(s.timeout_ms.unwrap_or(30000)).min(remaining);
    Ok(json!(command::step(cmd, &dir, limit, pending()).await?))
}

/// One-way boundary for MCP. Validation and budgeting have no process
/// handles, executor, or caller-controlled option to enable execution.
pub(crate) fn preview(root: &Path, input: &Value, read: impl FnOnce() -> Budget) -> Result<Value> {
    let plan = Plan::deserialize(input)?;
    let deps = plan.validate(root)?;
    Pool::new(&plan, read())?.preview(&deps)
}

async fn schedule(plan: &Plan, root: &Path) -> Result<Value> {
    let deps = plan.validate(root)?;
    let scheduler = schedule::Scheduler::new(plan, deps, Budget::local)?;
    scheduler
        .run(|i, deadline, _| execute(root, &plan.steps[i], deadline))
        .await
}

fn interruptible(work: impl std::future::Future<Output = Result<Value>>) -> Result<Value> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut interrupt = signal(SignalKind::interrupt())?;
            let mut terminate = signal(SignalKind::terminate())?;
            let mut hangup = signal(SignalKind::hangup())?;
            tokio::select! {
                result=work=>result,
                _=interrupt.recv()=>anyhow::bail!("plan interrupted"),
                _=terminate.recv()=>anyhow::bail!("plan terminated"),
                _=hangup.recv()=>anyhow::bail!("terminal disconnected"),
            }
        })
}

pub fn terminal(input: Value, dry_run: bool) -> Result<()> {
    let root = std::env::current_dir()?;
    if dry_run {
        println!("{}", preview(&root, &input, Budget::local)?);
        return Ok(());
    }
    let plan: Plan = serde_json::from_value(input)?;
    let result = interruptible(schedule(&plan, &root))?;
    println!("{result}");
    ensure!(result["ok"] == true, "one or more steps did not pass");
    Ok(())
}
