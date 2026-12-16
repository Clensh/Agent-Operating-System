//! A trusted argv command can own its own process pool. Charge each
//! additional worker before launch, then freeze the count for the command.
mod feedback;
mod sample;
mod timing;
mod variables;
pub(super) use feedback::Advice;
use variables::Variables;

use super::manifest::{MAX_LANES, provided};
use crate::run::{Step, admission::Target};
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

    pub fn report(&self, workers: usize) -> serde_json::Value {
        let mut status = serde_json::json!({"workers":workers});
        if let Some(env) = &self.env {
            status["env"] = serde_json::json!(env);
            if env.separate() {
                let mut phases = serde_json::Map::new();
                env.each(workers, |name, n| {
                    phases.insert(name.into(), n.into());
                });
                status["phase_workers"] = phases.into();
            }
        } else {
            status["argument_index"] = self.argument_index.into();
        }
        if let Some(cpu) = self.worker_millicores {
            status["reserved_millicores"] = (cpu * workers).into();
        }
        if let Some(cap) = self.retained_max {
            status["retained_max"] = cap.into();
        }
        if self.adaptive {
            status["adaptive"] = true.into();
        }
        if let Some(tasks) = self.worker_tasks {
            let parent = self.coordinator_tasks.map_or(0, |n| u64::from(n.get()));
            status["reserved_tasks"] = (parent + u64::from(tasks.get()) * workers as u64).into();
        }
        status
    }

    pub fn apply(&self, command: &mut Command, workers: usize) {
        debug_assert!((1..=self.max).contains(&workers));
        let slots = workers.to_string();
        if let Some(env) = &self.env {
            env.each(workers, |name, n| {
                if n == workers {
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
