use super::{manifest::Pipeline, prepare::Builds, progress::Progress, scratch};
use crate::{
    command,
    jobs::{commands, no_tests},
    run::{Step, under},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    future::pending,
    path::Path,
    time::{Duration, Instant},
};
use tokio::process::Command;

pub(super) struct Runner<'a> {
    pub root: &'a Path,
    pub pipeline: &'a Pipeline,
    pub builds: Option<&'a Builds>,
    pub observer: Option<&'a Progress<'a>>,
    pub scratch: scratch::Pool,
    pub commands: tokio::sync::Semaphore,
    pub history: Option<&'a super::history::History>,
    pub case_count: std::cell::Cell<usize>,
}

impl Runner<'_> {
    pub async fn step(&self, i: usize, deadline: Instant, threads: usize) -> Result<Value> {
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
        let dir = under(root, spec)?;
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
        if let Some(suite) = &pipeline.recipes[i].suite {
            let group = super::suite::Execution {
                runner: self,
                index: i,
                dir: &dir,
                deadline,
                threads,
            };
            let mut page = group.run(suite).await?;
            page["elapsed_ms"] = json!(started.elapsed().as_millis());
            return Ok(page);
        }
        let scratch = self.scratch.open(pipeline.recipes[i].scratch_mib)?;
        let commands = if let Some(task) = runner {
            commands::plan(task, &dir, threads)?
        } else {
            let cmd = if let Some(builds) = builds {
                let mut args = spec.argv.iter().map(|a| builds.argument(pipeline, a));
                let mut cmd = Command::new(args.next().context("missing program")?);
                cmd.args(args);
                cmd
            } else {
                let mut cmd = Command::new(&spec.argv[0]);
                cmd.args(&spec.argv[1..]);
                cmd
            };
            vec![cmd]
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        let mut clipped = false;
        let mut last = None;
        for mut cmd in commands {
            cmd.env("CI", "true")
                .env("AOS_THREADS", threads.to_string());
            Step::thread_env(&mut cmd, threads);
            if let Some(workspace) = &scratch {
                workspace.apply(&mut cmd);
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("step deadline reached")?;
            let mut page = command::step_observed(cmd, &dir, remaining, pending(), output).await?;
            if let Some(task) = runner {
                no_tests::validate(task, &mut page);
            }
            stdout.push_str(&page.stdout);
            stderr.push_str(&page.stderr);
            clipped |= page.clipped;
            let ok = page.ok;
            last = Some(page);
            if !ok {
                break;
            }
        }
        let mut output = last.context("empty CI command list")?;
        output.stdout = stdout;
        output.stderr = stderr;
        output.clipped = clipped;
        let mut page = json!(output);
        page["elapsed_ms"] = json!(started.elapsed().as_millis());
        if let Some(workspace) = scratch {
            page["scratch"] = json!(workspace.backend());
        }
        Ok(page)
    }
}
