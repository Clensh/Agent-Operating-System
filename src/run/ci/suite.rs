//! Execute independent test groups inside one dependency and resource
//! reservation. Only a trusted, explicitly selected manifest can opt in.
mod fixture;
mod lanes;
mod results;
mod spec;

use super::{
    execute::{self, Runner},
    scratch::Scratch,
};
use crate::{command, jobs::commands, run::under};
use anyhow::{Context, Result, ensure};
use fixture::Seed;
use futures_util::{StreamExt, stream::FuturesUnordered};
use lanes::Lanes;
use results::Outcomes;
use serde_json::{Value, json};
use spec::Case;
pub(super) use spec::Suite;
use std::{
    borrow::Cow,
    cmp::Reverse,
    path::Path,
    time::{Duration, Instant},
};
use tokio::process::Command;

pub(super) struct Execution<'r, 'a> {
    pub runner: &'r Runner<'a>,
    pub index: usize,
    pub dir: &'r Path,
    pub deadline: Instant,
    pub threads: usize,
}

fn program(argv: &[String]) -> Command {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd
}

impl Execution<'_, '_> {
    fn remaining(&self) -> Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .context("suite deadline reached")
    }

    async fn discover<'a>(&self, suite: &'a Suite) -> Result<Cow<'a, [Case]>> {
        if let Some(cases) = &suite.cases {
            return Ok(Cow::Borrowed(cases));
        }
        let argv = suite
            .discover
            .as_deref()
            .context("missing discovery command")?;
        let id = &self.runner.pipeline.plan.steps[self.index].id;
        let mut cmd = program(argv);
        execute::configure(&mut cmd, self.threads);
        let data = command::discover(cmd, self.dir, self.remaining()?, |chunk| {
            if let Some(live) = self.runner.observer {
                live.log.append(id, chunk);
            }
        })
        .await?;
        let cases: Vec<Case> = serde_json::from_str(&data).context("invalid test group list")?;
        spec::validate(self.dir, &cases)?;
        Ok(Cow::Owned(cases))
    }

    async fn one(
        &self,
        case: &Case,
        scratch: Option<&Scratch<'_>>,
        seed: Option<&Seed>,
    ) -> Result<command::Output> {
        let dir = under(self.dir, case.cwd.as_deref())?;
        let commands = if let Some(task) = case.runner {
            commands::plan(task, &dir, 1)?
        } else {
            vec![program(
                case.argv.as_deref().context("missing case command")?,
            )]
        };
        let temp = scratch.map(Scratch::for_case).transpose()?;
        let deadline = case
            .timeout_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms))
            .unwrap_or(self.deadline)
            .min(self.deadline);
        let file = if let Some(seed) = seed {
            Some(seed.fork(deadline).await?)
        } else {
            None
        };
        let step = &self.runner.pipeline.plan.steps[self.index].id;
        let label = format!("{step}/{}", case.id);
        execute::run_commands(
            commands,
            case.runner,
            &dir,
            deadline,
            1,
            |cmd| {
                if let Some(file) = &file {
                    cmd.env("AOS_FIXTURE", file.path());
                }
                if let (Some(space), Some(temp)) = (scratch, &temp) {
                    space.set_path(cmd, temp.path());
                }
            },
            |chunk| {
                if let Some(live) = self.runner.observer {
                    live.log.append(&label, chunk);
                }
            },
        )
        .await
    }

    pub async fn run(&self, suite: &Suite) -> Result<Value> {
        let began = Instant::now();
        let cases = self.discover(suite).await?;
        let count = cases.len();
        let total = self.runner.case_count.get() + count;
        ensure!(total <= 16384, "pipeline exceeds 16384 test groups");
        self.runner.case_count.set(total);
        let spec = &self.runner.pipeline.plan.steps[self.index];
        let recipe = &self.runner.pipeline.recipes[self.index];
        let times = self.runner.history.and_then(|history| {
            let key = history.case_key(&spec.id, &cases).ok()?;
            let old = history.read(&key, count).unwrap_or_default();
            Some((history, key, old))
        });
        let previous = |i: usize| {
            times
                .as_ref()
                .and_then(|(_, _, times)| times.get(i).copied())
        };
        let mut order: Vec<usize> = (0..count).collect();
        order
            .sort_by_key(|&i| Reverse(cases[i].estimate_ms.or_else(|| previous(i)).unwrap_or(100)));
        let scratch = self.runner.scratch.open(recipe.scratch_mib)?;
        let setup = began.elapsed();
        let seed = if let Some(spec) = &suite.fixture {
            Some(Seed::prepare(self, spec).await?)
        } else {
            None
        };
        let mut lanes = Lanes::new(
            suite,
            self.threads,
            recipe.elastic,
            spec.memory_mib.unwrap_or(128),
            recipe.scratch_mib.unwrap_or(0),
            count,
        )?;
        let start = Instant::now();
        let outcomes = self
            .dispatch(&cases, &order, &mut lanes, scratch.as_ref(), seed.as_ref())
            .await?;
        let elapsed = start.elapsed();
        let learned = times.as_ref().is_some_and(|(_, _, v)| !v.is_empty());
        if let Some((history, key, old)) = times {
            let costs = outcomes
                .costs
                .iter()
                .enumerate()
                .map(|(i, &ms)| (old.get(i).copied(), ms));
            history.stage(key, costs, elapsed.as_millis() as u64);
        }
        let mut page = outcomes.finish(&cases, setup, elapsed, lanes.increases, learned);
        if let Some(seed) = seed {
            page["suite"]["fixture"] = seed.report();
        }
        if let Some(scratch) = scratch {
            page["scratch"] = json!(scratch.backend());
        }
        Ok(page)
    }

    async fn dispatch(
        &self,
        cases: &[Case],
        order: &[usize],
        lanes: &mut Lanes,
        scratch: Option<&Scratch<'_>>,
        seed: Option<&Seed>,
    ) -> Result<Outcomes> {
        let mut active = FuturesUnordered::new();
        let mut extra = Vec::new();
        let mut results = Outcomes::new(cases.len());
        let mut next = 0;
        if let Some(live) = self.runner.observer {
            live.groups(self.index, cases.len(), 0, 0, None);
        }
        loop {
            let waiting = next < order.len() && Instant::now() < self.deadline;
            if waiting {
                lanes.refresh(active.len())?;
                while active.len() < lanes.allowed() && next < order.len() {
                    // One slot belongs to the outer step. Acquiring more
                    // must never wait while holding a slot another step needs.
                    if active.len() > extra.len() {
                        let Ok(slot) = self.runner.commands.try_acquire() else {
                            break;
                        };
                        extra.push(slot);
                    }
                    let i = order[next];
                    next += 1;
                    active.push(async move {
                        let start = Instant::now();
                        let result = self.one(&cases[i], scratch, seed).await;
                        (i, start.elapsed(), result)
                    });
                }
            }
            results.peak = results.peak.max(active.len());
            if active.is_empty() {
                break;
            }
            let wake = if waiting && next < order.len() {
                lanes.wake_after()
            } else {
                None
            };
            let finished = if let Some(delay) = wake {
                tokio::select! {
                    item=active.next()=>item,
                    _=tokio::time::sleep(delay)=>continue,
                }
            } else {
                active.next().await
            };
            let (i, elapsed, result) = finished.context("missing test command result")?;
            extra.truncate(active.len().saturating_sub(1));
            results.record(i, &cases[i], elapsed, result);
            if let Some(live) = self.runner.observer {
                live.groups(
                    self.index,
                    cases.len(),
                    next - active.len(),
                    results.passed,
                    results.reported,
                );
            }
        }
        Ok(results)
    }
}
