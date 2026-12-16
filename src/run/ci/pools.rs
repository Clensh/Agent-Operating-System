//! A trusted argv command can own its own process pool. Charge each
//! additional worker before launch, then freeze the count for the command.
use super::manifest::MAX_LANES;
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
    pub fn target(&mut self, step: &Step, scratch: u64) -> Result<Target> {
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
        // memory_mib includes the first worker, coordinator and scratch.
        // Each added slot costs one command, CPU and worker_mib. Only a
        // suite can adapt after launch, so never borrow slots for waits.
        Ok(Target::suite(
            self.max,
            self.worker_mib,
            self.worker_mib,
            false,
        ))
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
mod tests {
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
