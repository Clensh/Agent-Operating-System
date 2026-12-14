//! Validate all reservations before starting a command. Share a resource
//! model between preview and execution, without pretending a hint is a limit.
use super::{Plan, Step};
use crate::system::Budget;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::process::Command;

fn label(value: &str) -> bool {
    (1..=48).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Step {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(label(&self.id), "invalid step id");
        ensure!(
            self.exclusive.as_deref().is_none_or(label),
            "invalid exclusive group"
        );
        ensure!(
            (1..=256).contains(&self.threads.unwrap_or(1)),
            "invalid thread count"
        );
        ensure!(
            (1..=16_777_216).contains(&self.memory_mib.unwrap_or(1)),
            "invalid memory estimate"
        );
        Ok(())
    }

    pub(super) fn hint_threads(&self, cmd: &mut Command) {
        let Some(n) = self.threads else { return };
        // CLI flags and project configuration may take precedence. Keep
        // explicitly smaller numeric limits from the user's environment.
        for key in [
            "CARGO_BUILD_JOBS",
            "RUST_TEST_THREADS",
            "GOMAXPROCS",
            "RAYON_NUM_THREADS",
            "CMAKE_BUILD_PARALLEL_LEVEL",
            "OMP_NUM_THREADS",
            "DOTNET_PROCESSOR_COUNT",
            "npm_config_jobs",
        ] {
            let value = std::env::var(key)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|&v| v > 0)
                .map_or(n, |v| v.min(n));
            cmd.env(key, value.to_string());
        }
    }
}

pub(super) struct Pool<'a> {
    plan: &'a Plan,
    initial: Budget,
    pub current: Budget,
    pub limit: usize,
    pub active: Vec<usize>,
}

impl<'a> Pool<'a> {
    pub fn new(plan: &'a Plan, initial: Budget) -> Result<Self> {
        let limit = plan
            .parallelism
            .unwrap_or(2)
            .min(initial.command_parallelism)
            .min(plan.steps.len());
        let pool = Self {
            plan,
            initial,
            current: initial,
            limit,
            active: vec![],
        };
        for s in &plan.steps {
            ensure!(
                pool.fits(s),
                "step {} exceeds current capacity ({} CPU slots, {} MiB for commands, {} spare task slots)",
                s.id,
                initial.cpu_slots(),
                initial
                    .command_memory_mib
                    .map_or("unknown".into(), |n| n.to_string()),
                initial
                    .task_slots
                    .map_or("unknown".into(), |n| n.to_string())
            );
        }
        Ok(pool)
    }

    pub fn fits(&self, next: &Step) -> bool {
        let now = self.current;
        if self.active.len() >= self.limit.min(now.command_parallelism)
            || now.task_slots == Some(0)
            || now.command_memory_mib == Some(0)
        {
            return false;
        }
        let mut threads = next.threads.unwrap_or(1);
        let mut memory = next.memory_mib.unwrap_or(0);
        if now.command_memory_mib.is_some_and(|n| memory > n) {
            return false;
        }
        for &idx in &self.active {
            let step = &self.plan.steps[idx];
            if next.exclusive.is_some() && next.exclusive == step.exclusive {
                return false;
            }
            threads += step.threads.unwrap_or(1);
            memory += step.memory_mib.unwrap_or(128);
        }
        if !self.active.is_empty() && next.memory_mib.is_none() {
            memory += 128;
        }
        threads <= self.initial.cpu_slots().min(now.cpu_slots())
            && self.initial.command_memory_mib.is_none_or(|n| memory <= n)
    }

    pub fn preview(mut self, deps: &[Vec<usize>]) -> Result<Value> {
        let mut done = vec![false; self.plan.steps.len()];
        let mut waves = Vec::new();
        while done.contains(&false) {
            for (i, s) in self.plan.steps.iter().enumerate() {
                if !done[i] && deps[i].iter().all(|&d| done[d]) && self.fits(s) {
                    self.active.push(i);
                }
            }
            ensure!(!self.active.is_empty(), "plan cannot make progress");
            let wave: Vec<_> = self
                .active
                .drain(..)
                .map(|i| {
                    done[i] = true;
                    &self.plan.steps[i].id
                })
                .collect();
            waves.push(wave);
        }
        Ok(
            json!({"preview":true,"parallelism":self.limit,"budget":self.initial,"waves":waves,
            "note":"No commands executed. Waves assume equal durations. Actual launches follow completion, limits and failure propagation."}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backfill_small_steps_and_recheck_spare_memory() {
        let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
            {"id":"compile","argv":["cargo","build"],"threads":3,"memory_mib":2000},
            {"id":"link","argv":["cc"],"threads":1,"memory_mib":512},
            {"id":"fmt","argv":["cargo","fmt"],"memory_mib":128}
        ]}))
        .unwrap();
        let limit = Budget {
            cpu_millicores: 4000,
            command_parallelism: 4,
            command_memory_mib: Some(2304),
            task_slots: Some(128),
            ..Budget::local()
        };
        let mut pool = Pool::new(&plan, limit).unwrap();
        pool.active.push(0);
        assert!(!pool.fits(&plan.steps[1]));
        assert!(pool.fits(&plan.steps[2]));
        pool.current.command_memory_mib = Some(80);
        assert!(!pool.fits(&plan.steps[2]));
        assert!(Pool::new(&plan, pool.current).is_err());
        let preview = Pool::new(&plan, limit)
            .unwrap()
            .preview(&[vec![], vec![], vec![]])
            .unwrap();
        assert_eq!(preview["waves"], json!([["compile", "fmt"], ["link"]]));
    }
}
