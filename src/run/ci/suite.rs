//! Execute independent test groups inside one dependency and resource
//! reservation. Only a trusted, explicitly selected manifest can opt in.
mod fixture;
mod lanes;
mod order;
mod ready;
mod results;
mod slots;
mod spec;

use super::{
    affinity,
    execute::{self, Runner},
    report::{Capture, Checked},
    scratch::Scratch,
};
use crate::{
    command,
    jobs::commands,
    run::{admission::DEFAULT_MIB, under},
};
use anyhow::{Context, Result, ensure};
use fixture::Seed;
use futures_util::{StreamExt, stream::FuturesUnordered};
use lanes::Lanes;
use ready::Ready;
use results::Outcomes;
use serde_json::{Value, json};
use spec::Case;
pub(super) use spec::Suite;
use std::{
    borrow::Cow,
    path::Path,
    time::{Duration, Instant},
};
use tokio::process::Command;

pub(super) struct Execution<'r, 'a> {
    pub runner: &'r Runner<'a>,
    pub bytes: &'r super::sdk::Bytes,
    pub cpus: Option<&'r affinity::Pool>,
    pub index: usize,
    pub memory_mib: u64,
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
        self.runner.select_tools(self.index, &mut cmd);
        let data = command::discover(cmd, self.dir, self.remaining()?, |chunk| {
            if let Some(live) = self.runner.observer {
                live.log.append(id, chunk);
            }
        })
        .await?;
        let cases: Vec<Case> = serde_json::from_str(&data).context("invalid test group list")?;
        let scratch = self.runner.pipeline.recipes[self.index]
            .scratch_mib
            .unwrap_or(0);
        suite.validate_cases(self.dir, &cases, scratch)?;
        Ok(Cow::Owned(cases))
    }

    async fn one(
        &self,
        case: &Case,
        scratch: Option<&Scratch<'_>>,
        seed: Option<&Seed<'_>>,
        hint: Option<&affinity::Hint<'_>>,
    ) -> Result<(command::Output, Checked)> {
        let dir = under(self.dir, case.cwd.as_deref())?;
        let capture = Capture::open(case.report)?;
        let commands = if let Some(task) = case.runner {
            commands::plan(task, &dir, 1, |exe| self.bytes.program::<String>(exe, &[]))?
        } else {
            let argv = case.argv.as_deref().context("missing case command")?;
            let mut cmd = self.bytes.program(&argv[0], &argv[1..]);
            if let Some(file) = &capture {
                for arg in &argv[1..] {
                    if let Some(path) = file.argument(arg) {
                        cmd.arg(path);
                    } else {
                        cmd.arg(arg);
                    }
                }
            } else {
                cmd.args(&argv[1..]);
            }
            vec![cmd]
        };
        let temp = scratch.map(Scratch::for_case).transpose()?;
        let deadline = case
            .timeout_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms))
            .unwrap_or(self.deadline)
            .min(self.deadline);
        let (file, check) = if let Some(seed) = seed {
            seed.for_case(case, deadline).await?
        } else {
            (None, execute::Check::Runner(case.runner))
        };
        let check = if let Some(rules) = &case.expect_bytes {
            ensure!(
                matches!(check, execute::Check::Runner(None)),
                "conflicting stdout checks"
            );
            execute::Check::Stdout(rules.compile()?)
        } else {
            check
        };
        let step = &self.runner.pipeline.plan.steps[self.index].id;
        let label = format!("{step}/{}", case.id);
        let mut out = execute::run_commands(
            commands,
            check,
            &dir,
            deadline,
            1,
            |cmd| {
                self.runner.select_tools(self.index, cmd);
                self.bytes.apply(cmd);
                if let Some(hint) = hint {
                    hint.apply(cmd);
                }
                if let Some(file) = &file {
                    cmd.env("AOS_FIXTURE", file.path());
                } else if seed.is_some() {
                    cmd.env_remove("AOS_FIXTURE");
                }
                if let (Some(space), Some(temp)) = (scratch, &temp) {
                    space.set_path(cmd, temp.path());
                }
            },
            |_, chunk| {
                if let Some(live) = self.runner.observer {
                    live.log.append(&label, chunk);
                }
            },
        )
        .await?;
        let checked = if let Some(report) = case.report {
            report.check(&mut out, false, capture, &dir).await
        } else {
            Checked::default()
        };
        Ok((out, checked))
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
        let step_memory = spec.memory_mib.unwrap_or(DEFAULT_MIB);
        let budget = suite.reserve(&cases, step_memory, recipe.scratch_mib.unwrap_or(0))?;
        let times = self.runner.history.and_then(|history| {
            let key = history.case_key(&spec.id, &cases).ok()?;
            let old = history.read(&key, count).unwrap_or_default();
            Some((history, key, old))
        });
        let previous = |i: usize| {
            times
                .as_ref()
                .and_then(|(_, _, old)| old.costs_ms.get(i).copied())
        };
        let early =
            lanes::Launch::for_scratch(recipe.scratch_mib.is_some(), suite.fixture.is_some());
        let scratch = self.runner.scratch.open(
            recipe.scratch_mib,
            early.as_ref().map(|sample| sample.budget),
        )?;
        let setup = began.elapsed();
        let seed = if let Some(spec) = &suite.fixture {
            Some(Seed::prepare(self, spec, &cases, scratch.as_ref(), budget.index).await?)
        } else {
            None
        };
        let limit = self
            .runner
            .pipeline
            .plan
            .parallelism
            .unwrap_or(super::manifest::MAX_LANES);
        let waits = times.as_ref().map_or(&[][..], |(_, _, old)| &old.waits);
        let mut lanes = Lanes::new(
            suite,
            waits.len() >= 2,
            self,
            recipe.elastic,
            early,
            &budget,
            seed.as_ref()
                .map_or(count, |seed| seed.capacity(count))
                .min(limit),
        );
        let width = lanes.pairing_width();
        let copy_slots = seed.as_ref().and_then(Seed::slots);
        let limits = order::Limits {
            base: lanes.base,
            ceiling: lanes.ceiling,
            memory: self.memory_mib - budget.shared,
            costs: &budget.costs,
            copies: copy_slots.unwrap_or(0),
            writers: match (copy_slots, seed.as_ref()) {
                (Some(_), Some(seed)) => cases.iter().map(|case| seed.needs_copy(case)).collect(),
                _ => Vec::new(),
            },
        };
        let (mut ready, priority) = limits.plan(
            count,
            |i| cases[i].estimate_ms.or_else(|| previous(i)),
            waits,
            if limit > width { width } else { 0 },
        );
        let start = Instant::now();
        let mut outcomes = self
            .dispatch(
                &cases,
                &mut ready,
                &mut lanes,
                scratch.as_ref(),
                seed.as_ref(),
            )
            .await?;
        let elapsed = start.elapsed();
        let fixture = seed.map(Seed::finish).transpose()?;
        let learned = times
            .as_ref()
            .is_some_and(|(_, _, old)| !old.costs_ms.is_empty());
        if let Some((history, key, old)) = times {
            outcomes.waits.sort_unstable();
            let costs = outcomes
                .elapsed_us
                .iter()
                .enumerate()
                .map(|(i, &us)| (old.costs_ms.get(i).copied(), us.div_ceil(1000).max(1)));
            history.stage(
                key,
                costs,
                elapsed.as_millis() as u64,
                &old.waits,
                std::mem::take(&mut outcomes.waits),
                Vec::new(),
            );
        }
        let peak = if budget.costs.is_empty() {
            budget.group * outcomes.peak as u64
        } else {
            ready.peak_mib
        };
        let hints = outcomes.cpu_hints;
        let spans = std::mem::take(&mut outcomes.elapsed_us);
        let mut page = outcomes.finish(&cases, setup, elapsed, lanes.increases, learned);
        limits.report(&mut page["suite"], elapsed, &spans, priority);
        suite.report_memory(&cases, peak, &mut page["suite"]);
        if suite.spread_cpus {
            page["suite"]["cpu_hints"] = json!(hints);
        }
        page["suite"]["io_recoveries"] = json!(lanes.recoveries);
        page["suite"]["paired"] = json!(ready.paired);
        if let Some(fixture) = fixture {
            page["suite"]["fixture"] = fixture;
        }
        if let Some(scratch) = scratch {
            page["scratch"] = json!(scratch.backend());
        }
        Ok(page)
    }

    async fn dispatch(
        &self,
        cases: &[Case],
        ready: &mut Ready,
        lanes: &mut Lanes,
        scratch: Option<&Scratch<'_>>,
        seed: Option<&Seed<'_>>,
    ) -> Result<Outcomes> {
        let mut active = FuturesUnordered::new();
        let mut slots = slots::Slots::new(&self.runner.commands, self.runner.sole_step.subscribe());
        let mut results = Outcomes::new(cases.len());
        let mut recovery = self.runner.holds.recovery();
        // A CPU-bound command interrupted by the quota can look like
        // a long I/O wait. Check only runs that can publish timing hints.
        let guard = lanes.fractional && self.runner.history.is_some() && cases.len() > 1;
        let mut running = 0;
        let mut reserved = if self.runner.pipeline.recipes.len() > 1
            && self.runner.pipeline.recipes[self.index].elastic
        {
            self.threads
        } else {
            1
        };
        if let Some(live) = self.runner.observer {
            live.groups(self.index, cases.len(), 0, 0, None, None);
        }
        loop {
            if let Some(seed) = seed {
                seed.check()?;
            }
            // After setup each group uses one thread. A returning private
            // copy can replace at most the writer that just exited. This
            // bound only falls, unlike the pressure-adjusted launch limit.
            let eligible = ready.eligible();
            if reserved > 1 {
                let width = lanes.ceiling.min(active.len() + eligible);
                if width > 0 && width < reserved {
                    reserved = width;
                    self.runner
                        .returned_slots
                        .borrow_mut()
                        .push((self.index, width));
                }
            }
            let waiting = eligible > 0 && Instant::now() < self.deadline;
            let mut blocked = false;
            if waiting {
                // A completion can coincide with a sampling deadline. The
                // just-finished process occupied its slot during that sample.
                let mixed = !results.waits.is_empty() && results.passed > results.waits.len();
                let tail = mixed.then_some(active.len() + ready.len());
                lanes.refresh(
                    active.len(),
                    ready.used_mib,
                    running,
                    slots.solo(),
                    tail,
                    ready.only_waits(active.len()),
                );
                while let Some(ticket) = ready.claim(active.len(), lanes.live_mib, |pairs| {
                    if active.len() >= lanes.allowed(pairs) {
                        return false;
                    }
                    blocked = !slots.reserve(active.len());
                    !blocked
                }) {
                    let hint = self.cpus.and_then(affinity::Pool::take);
                    results.cpu_hints += usize::from(hint.is_some());
                    active.push(async move {
                        let meter = guard.then(crate::system::CpuSample::start).flatten();
                        let start = Instant::now();
                        let result = self
                            .one(&cases[ticket.index], scratch, seed, hint.as_ref())
                            .await;
                        (ticket, start.elapsed(), result, meter)
                    });
                }
            }
            running = active.len();
            results.peak = results.peak.max(running);
            if active.is_empty() {
                if !waiting {
                    break;
                }
                if !recovery.available() {
                    results.unavailable_mib = Some(lanes.live_mib);
                    break;
                }
                recovery.pause(self.deadline).await;
                lanes.recheck_idle();
                continue;
            }
            recovery.resumed();
            // Drop a newly reserved slot if a pressure sample lowered the cap.
            slots.release(running);
            let queued = waiting && ready.eligible() > 0;
            let wake = if queued { lanes.wake_after() } else { None };
            let Some(finished) = slots.wait(active.next(), blocked, wake).await? else {
                continue;
            };
            let (ticket, elapsed, result, meter) =
                finished.context("missing test command result")?;
            slots.release(active.len());
            let i = ticket.index;
            let actual_wait = results.record(i, &cases[i], elapsed, result, || {
                if guard { meter?.lost_us() } else { Some(0) }
            });
            ready.finish(ticket, actual_wait);
            if let Some(live) = self.runner.observer {
                live.groups(
                    self.index,
                    cases.len(),
                    cases.len() - ready.len() - active.len(),
                    results.passed,
                    results.reported,
                    results.failure(cases),
                );
            }
        }
        Ok(results)
    }
}
