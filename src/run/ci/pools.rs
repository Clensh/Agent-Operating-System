//! A trusted argv command can own its own process pool. Charge each
//! additional worker before launch, then freeze the count for the command.
use super::manifest::{MAX_LANES, provided};
use crate::run::{Step, admission::Target};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workers {
    pub env: Variables,
    max: usize,
    worker_mib: u64,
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
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum Variables {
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
        self.max = self.env.limit(self.max, |name| {
            std::env::var_os(name).map(|v| v.into_string().unwrap_or_default())
        })?;
        // Explicit shares for known waits disable CPU rounding and lending.
        // Admission charges the same amount for the first and later workers.
        if let Some(cpu) = self.worker_millicores {
            ensure!(
                (250..=1000).contains(&cpu),
                "worker_millicores must be 250 to 1000 per worker"
            );
            step.cpu_millicores = Some(cpu);
        }
        step.worker_tasks = self.worker_tasks;
        // The first worker, coordinator and scratch are already in memory_mib.
        Ok(Target::suite(
            self.max,
            self.worker_mib,
            self.worker_mib,
            false,
        ))
    }

    pub fn report(&self, workers: usize) -> serde_json::Value {
        let mut status = serde_json::json!({"env":self.env,"workers":workers});
        if let Some(cpu) = self.worker_millicores {
            status["reserved_millicores"] = (cpu * workers).into();
        }
        if let Some(tasks) = self.worker_tasks {
            status["reserved_tasks"] = (u64::from(tasks.get()) * workers as u64).into();
        }
        status
    }

    pub fn apply(&self, command: &mut Command, workers: usize) {
        debug_assert!((1..=self.max).contains(&workers));
        let slots = workers.to_string();
        for name in self.env.names() {
            command.env(name, &slots);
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
