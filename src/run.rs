//! Dependency-aware multi-command execution. This is a local terminal command,
//! never a remote shell endpoint or a read-only model tool.
mod admission;
use crate::{command, system::Budget};
use admission::Pool;
use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    id: String,
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    #[serde(default)]
    after: Vec<String>,
    threads: Option<usize>,
    cpu_millicores: Option<usize>,
    memory_mib: Option<u64>,
    exclusive: Option<String>,
    timeout_ms: Option<u64>,
}

fn under(root: &Path, step: &Step) -> Result<PathBuf> {
    let Some(cwd) = &step.cwd else {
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
        ensure!((1..=24).contains(&self.steps.len()), "expected 1–24 steps");
        ensure!(
            (1..=1200000).contains(&self.timeout_ms.unwrap_or(120000)),
            "invalid plan timeout"
        );
        ensure!(
            (1..=8).contains(&self.parallelism.unwrap_or(1)),
            "parallelism must be 1–8"
        );
        let mut deps = Vec::new();
        for (i, s) in self.steps.iter().enumerate() {
            s.validate()?;
            let previous = &self.steps[..i];
            ensure!(!previous.iter().any(|p| p.id == s.id), "duplicate step id");
            ensure!(
                !s.argv.is_empty()
                    && !s.argv[0].is_empty()
                    && s.argv.len() <= 256
                    && s.argv.iter().all(|arg| !arg.contains('\0')),
                "invalid argv for {}",
                s.id
            );
            ensure!(
                (1..=1200000).contains(&s.timeout_ms.unwrap_or(1)),
                "invalid step timeout"
            );
            under(root, s)?;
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

async fn execute(root: &Path, s: &Step, index: usize, deadline: Instant) -> (usize, Value) {
    let run = async {
        let dir = under(root, s)?;
        let mut cmd = Command::new(&s.argv[0]);
        cmd.args(&s.argv[1..]);
        s.hint_threads(&mut cmd);
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("Plan deadline reached")?;
        let limit = Duration::from_millis(s.timeout_ms.unwrap_or(30000)).min(remaining);
        command::step(cmd, &dir, limit, pending()).await
    };
    let mut data = match run.await {
        Ok(out) => json!(out),
        Err(e) => json!({"ok":false,"reason":format!("{e:#}")}),
    };
    data["id"] = json!(s.id);
    (index, data)
}

/// One-way boundary for MCP. Validation and budgeting have no process
/// handles, executor, or caller-controlled option to enable execution.
pub(crate) fn preview(root: &Path, input: Value) -> Result<Value> {
    let plan: Plan = serde_json::from_value(input)?;
    let deps = plan.validate(root)?;
    Pool::new(&plan, Budget::local())?.preview(&deps)
}

async fn schedule(plan: &Plan, root: &Path) -> Result<Value> {
    let deps = plan.validate(root)?;
    let total = plan.timeout_ms.unwrap_or(120000);
    let mut pool = Pool::new(plan, Budget::local())?;
    let begin = Instant::now();
    let mut sample = begin;
    let mut peak = 0;
    let deadline = begin + Duration::from_millis(total);
    let mut out = vec![Value::Null; plan.steps.len()];
    let mut started = vec![false; out.len()];
    let mut running = FuturesUnordered::new();
    loop {
        if sample.elapsed() >= Duration::from_millis(100) && started.contains(&false) {
            pool.current = Budget::local();
            sample = Instant::now();
        }
        for (i, step) in plan.steps.iter().enumerate() {
            if running.len() == pool.limit {
                break;
            }
            if started[i] || deps[i].iter().any(|&p| out[p].is_null()) {
                continue;
            }
            let blocked = deps[i].iter().find(|&&p| out[p]["ok"] != true);
            if let Some(&j) = blocked {
                out[i] =
                    json!({"id":step.id,"ok":false,"skipped":true,"blocked_by":plan.steps[j].id});
            } else if Instant::now() >= deadline {
                out[i] = json!({"id":step.id,"ok":false,"skipped":true,"reason":"Plan deadline reached"});
            } else if pool.fits(step) {
                pool.active.push(i);
                running.push(execute(root, step, i, deadline));
                peak = peak.max(running.len());
            } else if running.is_empty() {
                out[i] = json!({"id":step.id,"ok":false,"skipped":true,"reason":"Available resources fell below the requested budget"});
            } else {
                continue;
            }
            started[i] = true;
        }
        let Some((index, page)) = running.next().await else {
            break;
        };
        pool.active.retain(|&i| i != index);
        out[index] = page;
    }
    Ok(
        json!({"ok":out.iter().all(|item|item["ok"]==true), "steps":out,
        "parallelism":pool.limit,"peak_parallelism":peak,"elapsed_ms":begin.elapsed().as_millis()}),
    )
}

pub fn terminal(input: Value, dry_run: bool) -> Result<()> {
    let root = std::env::current_dir()?;
    if dry_run {
        println!("{}", preview(&root, input)?);
        return Ok(());
    }
    let plan: Plan = serde_json::from_value(input)?;
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut interrupt = signal(SignalKind::interrupt())?;
            let mut terminate = signal(SignalKind::terminate())?;
            let mut hangup = signal(SignalKind::hangup())?;
            tokio::select! {
                result=schedule(&plan,&root)=>result,
                _=interrupt.recv()=>anyhow::bail!("plan interrupted"),
                _=terminate.recv()=>anyhow::bail!("plan terminated"),
                _=hangup.recv()=>anyhow::bail!("terminal disconnected"),
            }
        })?;
    println!("{result}");
    ensure!(result["ok"] == true, "one or more steps did not pass");
    Ok(())
}
