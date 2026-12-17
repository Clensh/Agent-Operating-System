//! A trusted argv command can own its own process pool. Charge each
//! additional worker before launch, then freeze the count for the command.
mod feedback;
mod sample;
mod timing;
mod variables;
pub(super) use feedback::Advice;
use variables::Variables;

use super::manifest::{MAX_LANES, provided};
use crate::run::{
    Step,
    admission::{Allocation, Target},
};
use anyhow::{Context, Result, ensure};
pub(super) use sample::pool_wait;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workers {
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    env: Option<Variables>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    argument_index: Option<usize>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub(super) retained_max: Option<usize>,
    max: usize,
    worker_mib: u64,
    #[serde(skip)]
    fixed_mib: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) adaptive: bool,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    worker_millicores: Option<usize>,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    worker_tasks: Option<std::num::NonZeroU32>,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    coordinator_tasks: Option<std::num::NonZeroU32>,
}

const COUNT: &str = "@workers";

impl Workers {
    pub fn target(&mut self, step: &mut Step, scratch: u64) -> Result<Target> {
        ensure!(
            step.threads.is_none() && step.cpu_millicores.is_none(),
            "worker_pool requires automatic CPU allocation"
        );
        let memory = step
            .memory_mib
            .context("worker_pool requires memory_mib for the parent and first worker")?;
        ensure!(
            (1..=MAX_LANES).contains(&self.max)
                && (1..=memory.saturating_sub(scratch)).contains(&self.worker_mib),
            "worker_pool requires max from 1 to 64 and worker_mib within the step's usable memory"
        );
        if let Some(env) = &mut self.env {
            ensure!(
                !self.adaptive || !env.separate(),
                "adaptive needs one worker count across all phases"
            );
            self.max = env.limit(self.max, |name| {
                std::env::var_os(name).map(|v| v.into_string().unwrap_or_default())
            })?;
        } else {
            self.argument_index = Some(super::argument::position(&step.argv, COUNT)?);
        }
        if self.adaptive {
            ensure!(
                self.worker_tasks.is_some() && self.worker_millicores.is_none(),
                "adaptive worker_pool requires worker_tasks and no fixed worker_millicores"
            );
        }
        // Explicit shares for known waits disable CPU rounding and lending.
        // Admission charges the same amount for the first and later workers.
        if let Some(cpu) = self.worker_millicores {
            ensure!(
                (250..=1000).contains(&cpu),
                "worker_millicores must be 250 to 1000 per worker"
            );
            step.cpu_millicores = Some(cpu);
        }
        if let Some(parent) = self.coordinator_tasks {
            ensure!(
                self.worker_tasks.is_some(),
                "coordinator_tasks requires worker_tasks"
            );
            step.coordinator_tasks = parent.get();
        }
        step.worker_tasks = self.worker_tasks;
        // The first worker, coordinator and scratch are already in memory_mib.
        self.fixed_mib = memory - self.worker_mib;
        if let Some(env) = &self.env
            && let Some(costs) = env.costs(self)?
        {
            return Ok(Target::phases(self.max, self.worker_mib, costs));
        }
        Ok(Target::workers(self.max, self.worker_mib))
    }

    pub fn argument(
        &self,
        index: usize,
        value: &str,
        workers: usize,
    ) -> Option<std::ffi::OsString> {
        (self.argument_index == Some(index)).then(|| {
            let prefix = value
                .strip_suffix(COUNT)
                .expect("validated worker argument");
            format!("{prefix}{workers}").into()
        })
    }

    /// Live progress only needs the width range. Keep environment names
    /// and argument values out of the stream and persisted status.
    pub fn minimum(&self, a: Allocation) -> Option<u64> {
        let env = self.env.as_ref().filter(|v| v.separate())?;
        let mut min = a.threads;
        env.each(self, a.threads, a.memory_mib, a.tasks, |_, n, _| {
            min = min.min(n)
        });
        (min < a.threads).then_some(min as u64)
    }

    pub fn describe_phases(
        &self,
        status: &mut serde_json::Value,
        workers: usize,
        memory_mib: u64,
        tasks: u64,
    ) {
        let Some(env) = self.env.as_ref().filter(|v| v.separate()) else {
            return;
        };
        let mut phases = serde_json::Map::new();
        let mut by_memory = Vec::new();
        let mut by_tasks = Vec::new();
        let mut min = workers;
        env.each(self, workers, memory_mib, tasks, |name, n, limited| {
            min = min.min(n);
            phases.insert(name.into(), n.into());
            if limited.memory {
                by_memory.push(name.to_owned());
            }
            if limited.tasks {
                by_tasks.push(name.to_owned());
            }
        });
        status["phase_workers"] = phases.into();
        if min < workers {
            status["min_workers"] = min.into();
        }
        if !by_memory.is_empty() {
            status["memory_limited_phases"] = by_memory.into();
        }
        if !by_tasks.is_empty() {
            status["task_limited_phases"] = by_tasks.into();
        }
    }

    pub fn report(&self, a: Allocation) -> serde_json::Value {
        let mut status = serde_json::json!({"workers":a.threads});
        if let Some(env) = &self.env {
            status["env"] = serde_json::json!(env);
            self.describe_phases(&mut status, a.threads, a.memory_mib, a.tasks);
        } else {
            status["argument_index"] = self.argument_index.into();
        }
        if let Some(cpu) = self.worker_millicores {
            status["reserved_millicores"] = (cpu * a.threads).into();
        }
        if let Some(cap) = self.retained_max {
            status["retained_max"] = cap.into();
        }
        if self.adaptive {
            status["adaptive"] = true.into();
        }
        if self.worker_tasks.is_some() {
            status["reserved_tasks"] = a.tasks.into();
        }
        status
    }

    pub fn apply(&self, command: &mut Command, a: Allocation) {
        debug_assert!((1..=self.max).contains(&a.threads));
        let slots = a.threads.to_string();
        if let Some(env) = &self.env {
            env.each(self, a.threads, a.memory_mib, a.tasks, |name, n, _| {
                if n == a.threads {
                    command.env(name, &slots);
                } else {
                    command.env(name, n.to_string());
                }
            });
        }
        command.env("AOS_THREADS", slots);
    }
}

#[cfg(test)]
mod tests;
