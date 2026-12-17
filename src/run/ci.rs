//! The CI executor is shared by the terminal and durable worker. Planning
//! is a separate read-only entry point with no switch that can start a task.
mod affinity;
mod argument;
mod browsers;
mod cache;
mod digest;
mod execute;
mod foreground;
pub use foreground::foreground;
mod history;
mod init;
mod inputs;
mod log;
mod manifest;
mod node_cache;
mod pools;
mod preflight;
mod prepare;
mod priority;
pub(crate) mod progress;
mod records;
mod report;
mod scratch;
mod sdk;
mod select;
mod startup;
mod suite;
mod summary;
mod toolchain;
use super::{
    Budget, interruptible,
    schedule::{Samples, Scheduler},
};
use crate::{
    project::{Git, Index, Overlay, files, proposed},
    system::Paths,
};
use anyhow::{Context, Result, bail, ensure};
use manifest::Pipeline;
pub(crate) use preflight::{preflight, waiting_for_capacity};
use select::Scope;
use serde_json::{Value, json};
use std::{io::Read, path::Path, time::Instant};
pub(crate) use summary::summary;
pub use toolchain::launch;

// Long suites have separate limits from interactive command graphs.
pub(crate) const DEFAULT_TEST_MS: u64 = 60 * 60 * 1000;
pub(crate) const MAX_TEST_MS: u64 = 4 * DEFAULT_TEST_MS;

struct Request {
    pipeline: Pipeline,
    scope: Scope,
    order: Vec<usize>,
    history: Option<history::History>,
}

impl Request {
    fn load(
        root: &Path,
        base: Option<&str>,
        prime: Option<&Overlay>,
        learn: Option<&Paths>,
        worker: bool,
    ) -> Result<Self> {
        let mut pipeline = Pipeline::load(root, worker)?;
        let history =
            learn.and_then(|paths| history::History::load(root, paths, &mut pipeline, worker));
        let mut scope = Scope::select(&mut pipeline, root, base);
        if let Some(changes) = prime {
            prepare::select(&mut pipeline, changes)?;
            scope.info = json!({"full":false,"reason":"prepare only","patch_files":changes.len()});
        }
        let order = priority::order(&pipeline);
        Ok(Self {
            pipeline,
            scope,
            order,
            history,
        })
    }

    fn execution(&self) -> Result<Scheduler<'_>> {
        let pool = self.order.len() > 1
            && self
                .pipeline
                .recipes
                .iter()
                .any(|r| r.worker_pool.is_some());
        self.scheduler(if pool {
            Samples::Pools(Default::default())
        } else {
            Samples::Read(Budget::ci)
        })
    }

    fn scheduler(&self, samples: Samples) -> Result<Scheduler<'_>> {
        let mut s =
            Scheduler::with_samples(&self.pipeline.plan, self.pipeline.deps.clone(), samples)?;
        s.order.clone_from(&self.order);
        s.threads = priority::threads(&self.pipeline, &self.order);
        Ok(s)
    }

    fn describe(&self, mut result: Value) -> Value {
        if self.pipeline.capacity_wait_ms > 0 {
            result["capacity_wait_limit_ms"] = json!(self.pipeline.capacity_wait_ms);
        }
        result["scope"] = self.scope.info.clone();
        result["manifest_sha256"] = json!(self.pipeline.hash);
        result["priority"] = json!(
            self.order
                .iter()
                .map(|&i| &self.pipeline.plan.steps[i].id)
                .collect::<Vec<_>>()
        );
        result
    }
}

pub(crate) fn preview(root: &Path, base: Option<&str>, worker: bool) -> Result<Value> {
    let request = Request::load(root, base, None, Some(&Paths::from_env()), worker)?;
    let mut result = request
        .scheduler(Samples::Read(if worker {
            Budget::worker
        } else {
            Budget::ci
        }))?
        .preview()?;
    result["target"] = json!(if worker { "queue" } else { "terminal" });
    result["steps"] = request
        .pipeline
        .plan
        .steps
        .iter()
        .zip(&request.pipeline.recipes)
        .map(|(step, recipe)| {
            let mut description = json!({
                "id": step.id,
                "runner": recipe.runner.map(|t|t.name().trim_start_matches("test_")),
                "estimate_ms": recipe.estimate_ms,
                "observed_ms": recipe.observed_ms,
                "previous_wait": recipe.target.waited || step.worker_share.is_some(),
                "learned_worker_millicores": step.worker_share,
                "toolchain": recipe.toolchain.as_ref().map(|t|t.name),
                "report": recipe.report,
                "worker_pool": recipe.worker_pool,
                "node_compile_cache": recipe.node_compile_cache,
                "suite": recipe.suite.as_ref().map(|spec|spec.preview()),
                "after": step.after,
                "prepare": recipe.prepare.is_some(),
                "native_bytes": recipe.native_bytes,
                "scratch_mib": recipe.scratch_mib,
                "auto_threads": recipe.elastic,
                "inputs": recipe.inputs.len()
            });
            if let Some(pool) = &recipe.worker_pool
                && let Some(n) = result["thread_plan"][&step.id].as_u64()
                && let Some(mib) = result["memory_plan_mib"][&step.id].as_u64()
            {
                let tasks = result
                    .get("task_plan")
                    .and_then(|v| v[&step.id].as_u64())
                    .unwrap_or(n);
                pool.describe_phases(&mut description["worker_pool"], n as usize, mib, tasks);
            }
            description
        })
        .collect();
    Ok(request.describe(result))
}

fn verified_manifest(root: &Path) -> Result<bool> {
    Ok(Index::for_files(root, &[manifest::FILE])?.contains(manifest::FILE))
}

fn matches(root: &Path, expected: &str) -> bool {
    Git.fingerprint(root)
        .ok()
        .and_then(|fp| fp.sha256)
        .as_deref()
        == Some(expected)
}

#[derive(Default)]
pub(crate) struct Options<'a> {
    base: Option<&'a str>,
    expected: Option<&'a str>,
    fresh: bool,
    prime: bool,
    patch: Option<Value>,
    observer: Option<&'a progress::Progress<'a>>,
}

impl<'a> Options<'a> {
    pub(crate) fn guarded(expected: &'a str, observer: &'a progress::Progress<'a>) -> Self {
        Self {
            expected: Some(expected),
            observer: Some(observer),
            ..Self::default()
        }
    }
}

pub(crate) async fn run(root: &Path, paths: &Paths, options: Options<'_>) -> Result<Value> {
    let started = Instant::now();
    let Options {
        base,
        expected,
        fresh,
        prime,
        patch,
        observer,
    } = options;
    ensure!(paths.mode().ci, "CI is disabled on this host");
    ensure!(!paths.draining(), "maintenance pending");
    let overlay = patch
        .map(|input| proposed(root, input))
        .transpose()?
        .unwrap_or_default();
    let request = Request::load(
        root,
        base,
        prime.then_some(&overlay),
        (!fresh && !prime).then_some(paths),
        observer.is_some(),
    )?;
    let guard = request.scope.fingerprint.as_deref();
    if expected.is_some() || guard.is_some() {
        ensure!(
            verified_manifest(root)?,
            "the CI manifest must be part of the verified Git inputs"
        );
    }
    if let Some(hash) = expected {
        ensure!(
            guard.map_or_else(|| matches(root, hash), |v| hash == v),
            "Git fingerprint changed or cannot be verified"
        );
    }
    let pipeline = &request.pipeline;
    let builds = prepare::Builds::open(root, paths, pipeline, overlay, fresh, prime)?;
    let expected = expected.or(guard);
    let (schedule, waiting_since) = request
        .admit(root, paths, builds.as_ref(), expected)
        .await?;
    let runner = execute::Runner {
        root,
        paths,
        pipeline,
        builds: builds.as_ref(),
        observer,
        scratch: scratch::Pool::default(),
        cpus: affinity::Pool::default(),
        commands: tokio::sync::Semaphore::new(
            pipeline.plan.parallelism.unwrap_or(manifest::MAX_LANES),
        ),
        history: request.history.as_ref(),
        case_count: std::cell::Cell::new(0),
        holds: Default::default(),
        returned_slots: Default::default(),
        sole_step: tokio::sync::watch::Sender::new(false),
    };
    let capacity_wait_ms = waiting_since.map_or(0, |t| t.elapsed().as_millis());
    let mut result = schedule
        .run_observed(
            waiting_since,
            &runner.holds,
            |index, deadline, allocation| {
                if let Some(live) = observer {
                    live.start(index, allocation);
                }
                runner.step(index, deadline, allocation)
            },
            |out, active| {
                let solo = active == 1;
                if *runner.sole_step.borrow() != solo {
                    runner.sole_step.send_replace(solo);
                }
                if let Some(live) = observer {
                    live.observe(pipeline, out)
                }
            },
            || runner.returned_slots.borrow_mut().pop(),
        )
        .await?;
    if result["ok"] == true {
        if let Err(e) = request.recheck(root, builds.as_ref(), expected) {
            result["ok"] = json!(false);
            result["reason"] = json!(e.to_string());
        } else if let Some(hash) = expected {
            result["checked_sha256"] = json!(hash);
        }
    }
    if request.scope.info["full"] == true
        && let Some(history) = &request.history
    {
        if result["ok"] == true {
            let _ = history.record(root, pipeline, &result);
        } else {
            let _ = history.retire_pools(root, pipeline);
        }
    }
    if pipeline.capacity_wait_ms > 0 {
        result["capacity_wait_ms"] = json!(capacity_wait_ms);
    }
    result["preparation_only"] = json!(prime);
    result["wall_ms"] = json!(started.elapsed().as_millis());
    Ok(request.describe(result))
}

pub fn terminal(args: &[String]) -> Result<()> {
    let root = std::env::current_dir()?.canonicalize()?;
    let paths = Paths::from_env();
    let (action, options) = args.split_first().context(
        "expected aos ci init, exec, plan, prime, run, browsers, assert-json, assert-records, reduce or sdk",
    )?;
    if matches!(action.as_str(), "assert-json" | "assert-records" | "reduce") {
        return crate::command::assertions::session(action, options);
    }
    if action == "browsers" {
        return browsers::check(&root, options);
    }
    if action == "sdk" {
        return sdk::show(options);
    }
    if action == "init" {
        ensure!(paths.mode().ci && !paths.draining(), "CI unavailable");
        println!("{}", init::init(&root, options)?);
        return Ok(());
    }
    let mut config = Options {
        prime: action == "prime",
        ..Options::default()
    };
    let mut patch = false;
    let mut human = false;
    let mut flags = options.iter().map(String::as_str);
    while let Some(key) = flags.next() {
        match key {
            "--base" if !config.prime && config.base.is_none() => {
                config.base = Some(flags.next().context("missing base")?)
            }
            "--expect" if action == "run" && config.expected.is_none() => {
                config.expected = Some(flags.next().context("missing fingerprint")?)
            }
            "--fresh" if action == "run" && !config.fresh => config.fresh = true,
            "--patch" if config.prime && !patch => patch = true,
            "--summary" if action == "run" && !human => human = true,
            _ => bail!("unknown or duplicate CI option"),
        }
    }
    match action.as_str() {
        "plan" => println!("{}", preview(&root, config.base, false)?),
        "run" | "prime" => {
            if config.prime {
                let _ = rustix::process::nice(10);
                if patch {
                    let mut data = Vec::new();
                    let max = crate::protocol::MAX_REQUEST;
                    std::io::stdin()
                        .lock()
                        .take(max + 1)
                        .read_to_end(&mut data)?;
                    ensure!(data.len() as u64 <= max, "patch too large");
                    config.patch = Some(serde_json::from_slice(&data)?);
                }
            }
            let value = interruptible(run(&root, &paths, config))?;
            if human {
                print!("{}", summary(&value));
            } else {
                println!("{value}");
            }
            ensure!(value["ok"] == true, "CI failed");
        }
        _ => bail!(
            "expected aos ci init, exec, plan, prime, run, browsers, assert-json, assert-records, reduce or sdk"
        ),
    }
    Ok(())
}
