//! A trusted argv command can own its own process pool. Charge each
//! additional worker before launch, then freeze the count for the command.
mod feedback;
mod sample;
pub(super) use feedback::Advice;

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

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Variables {
    One(String),
    Sequential(Vec<String>),
}

impl Variables {
    fn names(&self) -> &[String] {
        match self {
            Self::One(name) => std::slice::from_ref(name),
            Self::Sequential(names) => names,
        }
    }

    fn limit(&self, mut max: usize, read: impl Fn(&str) -> Option<String>) -> Result<usize> {
        let names = self.names();
        ensure!(
            (1..=8).contains(&names.len()),
            "worker_pool needs 1 to 8 variables"
        );
        for (i, name) in names.iter().enumerate() {
            ensure!(
                name.len() <= 64
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                    && name.ends_with("_WORKERS")
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                    && !names[..i].contains(name),
                "worker_pool needs distinct uppercase variables ending in _WORKERS"
            );
            if let Some(value) = read(name) {
                let n = value
                    .parse::<usize>()
                    .ok()
                    .filter(|&v| v > 0)
                    .with_context(|| {
                        format!("worker_pool inherited an invalid limit for {name}")
                    })?;
                max = max.min(n);
            }
        }
        Ok(max)
    }
}

const COUNT: &str = "@workers";

// Without an env binding, accept exactly one count position. Keep the
// executable, paths, shell fragments and all other arguments literal.
fn count_position(argv: &[String]) -> Result<usize> {
    let mut found = None;
    for (index, value) in argv.iter().enumerate().filter(|(_, s)| s.contains(COUNT)) {
        let valid = value == COUNT
            || value
                .strip_suffix(COUNT)
                .and_then(|v| v.strip_suffix('='))
                .and_then(|v| v.strip_prefix("--").or_else(|| v.strip_prefix('-')))
                .is_some_and(|flag| {
                    flag.starts_with(|c: char| c.is_ascii_alphabetic())
                        && flag
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
                });
        ensure!(
            index > 0 && valid && found.is_none(),
            "expected one @workers argument or -flag=@workers after the program"
        );
        found = Some(index);
    }
    found.context("worker_pool requires env or an @workers argument")
}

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
        if let Some(env) = &self.env {
            self.max = env.limit(self.max, |name| {
                std::env::var_os(name).map(|v| v.into_string().unwrap_or_default())
            })?;
        } else {
            self.argument_index = Some(count_position(&step.argv)?);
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
            for name in env.names() {
                command.env(name, &slots);
            }
        }
        command.env("AOS_THREADS", slots);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod variable_tests {
    use super::*;
    #[test]
    fn inherited_limit_can_only_narrow_the_pool() {
        let env = Variables::One("APP_WORKERS".into());
        let limit = |max, value: &str| env.limit(max, |_| Some(value.into()));
        assert_eq!(limit(8, "3").unwrap(), 3);
        assert_eq!(limit(3, "12").unwrap(), 3);
        for value in ["", "0", "auto", "-1"] {
            assert!(limit(8, value).is_err());
        }
    }
}
