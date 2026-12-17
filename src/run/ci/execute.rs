use super::{manifest::Pipeline, prepare::Builds, progress::Progress, scratch};
use crate::{
    command,
    jobs::{Task, commands, no_tests},
    run::{Step, admission::Allocation, under},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};
use tokio::process::Command;

pub(super) struct Runner<'a> {
    pub root: &'a Path,
    pub paths: &'a crate::system::Paths,
    pub pipeline: &'a Pipeline,
    pub builds: Option<&'a Builds>,
    pub observer: Option<&'a Progress<'a>>,
    pub scratch: scratch::Pool,
    pub cpus: super::affinity::Pool,
    pub commands: tokio::sync::Semaphore,
    pub history: Option<&'a super::history::History>,
    pub case_count: std::cell::Cell<usize>,
    pub holds: crate::run::recovery::Holds,
    /// (Step index, upper bound on simultaneous groups) after a suite shrinks.
    pub returned_slots: std::cell::RefCell<Vec<(usize, usize)>>,
    pub sole_step: tokio::sync::watch::Sender<bool>,
}

impl Runner<'_> {
    pub(super) fn select_tools(&self, i: usize, cmd: &mut Command) {
        if let Some(tools) = &self.pipeline.recipes[i].toolchain {
            tools.apply(cmd);
        }
    }

    pub async fn step(&self, i: usize, deadline: Instant, allocation: Allocation) -> Result<Value> {
        let threads = allocation.threads;
        let (root, pipeline, builds, observer) =
            (self.root, self.pipeline, self.builds, self.observer);
        let started = Instant::now();
        let spec = &pipeline.plan.steps[i];
        let output = |chunk: &[u8]| {
            if let Some(live) = observer {
                live.log.append(&spec.id, chunk);
            }
        };
        let runner = pipeline.recipes[i].runner;
        let dir = under(root, spec.cwd.as_deref())?;
        let deadline = spec
            .timeout_ms
            .map(|ms| started + Duration::from_millis(ms))
            .unwrap_or(deadline)
            .min(deadline);
        // Commands inside suites share the same graph-wide process limit.
        let _slot = tokio::time::timeout_at(deadline.into(), self.commands.acquire())
            .await
            .context("step deadline reached while waiting for a command slot")??;
        if let Some(prep) = &pipeline.recipes[i].prepare {
            return builds
                .context("missing build snapshot")?
                .build(pipeline, i, prep, deadline, threads, output)
                .await;
        }
        let bytes = super::sdk::Bytes::new(pipeline.recipes[i].native_bytes);
        let finish = |page: &mut Value| {
            bytes.report(page);
            if let Some(tools) = &pipeline.recipes[i].toolchain {
                page["toolchain"] = json!(tools.name);
            }
            page["elapsed_ms"] = json!(started.elapsed().as_millis());
        };
        if let Some(suite) = &pipeline.recipes[i].suite {
            let group = super::suite::Execution {
                runner: self,
                bytes: &bytes,
                cpus: suite.spread_cpus.then_some(&self.cpus),
                index: i,
                memory_mib: allocation.memory_mib,
                dir: &dir,
                deadline,
                threads,
            };
            let mut page = group.run(suite).await?;
            finish(&mut page);
            return Ok(page);
        }
        let scratch = self.scratch.open(pipeline.recipes[i].scratch_mib, None)?;
        let pool = pipeline.recipes[i].worker_pool.as_ref();
        let reporter = pipeline.recipes[i].report;
        let capture = super::report::Capture::open(reporter)?;
        let commands = if let Some(task) = runner {
            commands::plan(task, &dir, threads, |exe| bytes.program::<String>(exe, &[]))?
        } else {
            // Bind after admission. The available width may have changed
            // since planning. Only replacements need new strings.
            let mut args = spec.argv.iter().enumerate().map(|(index, arg)| {
                pool.and_then(|w| w.argument(index, arg, threads))
                    .or_else(|| capture.as_ref().and_then(|f| f.argument(arg)))
                    .or_else(|| builds.and_then(|b| b.argument(pipeline, arg)))
                    .map_or_else(|| Cow::Borrowed(OsStr::new(arg)), Cow::Owned)
            });
            let mut cmd = bytes.program(args.next().context("missing program")?, &spec.argv[1..]);
            cmd.args(args);
            vec![cmd]
        };
        let adaptive = pipeline.recipes[i].adaptive_pool();
        let watch = self
            .history
            .filter(|h| h.track_waits && (adaptive || pipeline.recipes[i].target.can_wait(spec)))
            .and_then(|_| crate::system::CpuSample::for_commands());
        let cache = pipeline.recipes[i]
            .node_compile_cache
            .then(|| super::node_cache::create(scratch.as_ref()))
            .transpose()?;
        let partial = reporter
            .is_some_and(super::report::Reporter::is_vitest)
            .then(std::cell::RefCell::<super::report::Observed>::default);
        let mut output = run_commands(
            commands,
            Check::Runner(runner),
            &dir,
            deadline,
            // A managed process pool owns all the slots. Libraries inside each
            // worker still get a single thread, as with independent suite cases.
            if pool.is_some() { 1 } else { threads },
            |cmd| {
                if let Some(workers) = pool {
                    workers.apply(cmd, allocation);
                }
                if let Some(dir) = &cache {
                    cmd.env("NODE_COMPILE_CACHE", dir);
                }
                self.select_tools(i, cmd);
                bytes.apply(cmd);
                if let Some(workspace) = &scratch {
                    workspace.apply(cmd);
                }
            },
            |stream, chunk| {
                output(chunk);
                if stream == command::Stream::Stdout
                    && let Some(reader) = &partial
                    && let Some(counts) = reader.borrow_mut().feed(chunk)
                    && let Some(live) = observer
                {
                    live.files(i, counts);
                }
            },
        )
        .await?;
        let checked = if let Some(r) = reporter {
            Some(r.check(&mut output, true, capture, &dir).await)
        } else {
            None
        };
        let mut page = json!(output);
        if let Some(result) = checked {
            result.record(&mut page);
        }
        // File lines can describe attempts. Only attach them if the
        // process did not produce the authoritative terminal report.
        if page.get("vitest").is_none()
            && let Some(counts) = partial.and_then(|reader| reader.into_inner().counts())
        {
            page["vitest_partial"] = json!(counts);
        }
        if cache.is_some() {
            page["node_compile_cache"] = json!(true);
        }
        if let Some(workers) = pool {
            page["worker_pool"] = workers.report(allocation);
            if let Some(share) = spec.worker_share {
                page["worker_pool"]["learned_worker_millicores"] = json!(share);
            }
        }
        if pipeline.recipes[i].target.waited || spec.worker_share.is_some() {
            page["previous_wait"] = json!(true);
        }
        if output.ok
            && let Some(sample) = watch
        {
            if adaptive {
                if let Some(wait) = super::pools::pool_wait(
                    output.elapsed_ms,
                    threads,
                    output.cost,
                    allocation.pair_millicores,
                    &page,
                    || sample.command_cpu(),
                ) && (!wait.retain_only || spec.worker_share.is_some())
                {
                    page["observed_wait"] = json!(true);
                    page["worker_pool"]["measured_cpu_us"] = json!(wait.charged_us);
                    page["worker_pool"]["spare_cpu"] = json!(wait.spare);
                    if let Some(pair) = allocation.pair_millicores {
                        page["worker_pool"]["pair_millicores"] = json!(pair);
                    }
                    if wait.timed_pair {
                        page["worker_pool"]["timed_pair"] = json!(true);
                    }
                    if wait.retain_only {
                        page["worker_pool"]["retain_only"] = json!(true);
                    }
                }
            } else if output.elapsed_ms >= 64
                && output
                    .cost
                    .cpu_us
                    .is_some_and(|us| u128::from(us) <= 100 * output.elapsed_ms)
                && super::history::waiting_after(
                    started.elapsed().as_micros(),
                    output.elapsed_ms,
                    output.cost,
                    || sample.lost_us(),
                )
            {
                page["observed_wait"] = json!(true);
            }
        }
        finish(&mut page);
        if let Some(workspace) = scratch {
            page["scratch"] = json!(workspace.backend());
        }
        Ok(page)
    }
}

pub(super) fn configure(cmd: &mut Command, threads: usize) {
    cmd.env_remove("AOS_FIXTURE")
        .env_remove("AOS_BYTES_SDK")
        .env("CI", "true")
        .env("AOS_THREADS", threads.to_string());
    Step::thread_env(cmd, threads);
}

pub(super) enum Check {
    Runner(Option<Task>),
    Stdout(command::Expected),
}

/// Native checks can require multiple commands (configure, build, test).
/// A case and an ordinary step share their deadlines and result checks.
pub(super) async fn run_commands(
    commands: Vec<Command>,
    check: Check,
    dir: &Path,
    deadline: Instant,
    threads: usize,
    setup: impl Fn(&mut Command),
    observe: impl Fn(command::Stream, &[u8]),
) -> Result<command::Output> {
    let (runner, mut stdout) = match check {
        Check::Runner(task) => (task, None),
        Check::Stdout(expected) => {
            anyhow::ensure!(
                commands.len() == 1,
                "stdout comparison requires one command"
            );
            (None, Some(expected))
        }
    };
    let mut previous: Option<command::Output> = None;
    for mut cmd in commands {
        configure(&mut cmd, threads);
        setup(&mut cmd);
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("step deadline reached")?;
        let mut output =
            command::step_observed(cmd, dir, remaining, stdout.take(), &observe).await?;
        if let Some(task) = runner {
            no_tests::validate(task, &mut output);
        }
        if let Some(mut log) = previous {
            log.stdout.push_str(&output.stdout);
            log.stderr.push_str(&output.stderr);
            output.stdout = log.stdout;
            output.stderr = log.stderr;
            output.clipped |= log.clipped;
            output.elapsed_ms = output.elapsed_ms.saturating_add(log.elapsed_ms);
            output.cost = log.cost.add(output.cost);
        }
        if !output.ok {
            return Ok(output);
        }
        previous = Some(output);
    }
    previous.context("empty CI command list")
}
