//! Validate all reservations before starting a command. Share a resource
//! model between preview and execution, without pretending a hint is a limit.
use super::{Plan, Step};
use crate::system::Budget;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::process::Command;

const EXTRA_MIB: u64 = 384;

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
        if let Some(cpu) = self.cpu_millicores {
            ensure!(
                (1..=1000).contains(&cpu) && self.threads.unwrap_or(1) == 1,
                "cpu_millicores must be 1–1000 for a single-threaded step"
            );
        }
        Ok(())
    }

    fn cpu(&self, available: usize) -> usize {
        self.cpu_millicores
            .unwrap_or_else(|| match self.threads.unwrap_or(1) {
                1 => available.min(1000),
                n => n * 1000,
            })
    }

    pub(super) fn hint_threads(&self, cmd: &mut Command) {
        let Some(n) = self.threads.or(self.cpu_millicores.map(|_| 1)) else {
            return;
        };
        Self::thread_env(cmd, n);
    }

    pub(super) fn thread_env(cmd: &mut Command, n: usize) {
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

impl Plan {
    fn concurrency(&self, budget: Budget) -> usize {
        if self
            .steps
            .iter()
            .any(|s| s.cpu_millicores.is_some() || s.memory_mib.is_some())
        {
            budget.hinted_parallelism
        } else {
            budget.command_parallelism
        }
    }
}

pub(super) struct Pool<'a> {
    plan: &'a Plan,
    initial: Budget,
    current: Budget,
    active_at_sample: Vec<usize>,
    pub limit: usize,
    pub active: Vec<usize>,
    extra: Vec<usize>,
}

#[derive(Clone, Copy)]
struct Reservation {
    memory_mib: u64,
    tasks: u64,
}

impl Reservation {
    fn for_step(step: &Step, default_mib: u64) -> Self {
        Self {
            memory_mib: step.memory_mib.unwrap_or(default_mib),
            tasks: step.threads.unwrap_or(1) as u64,
        }
    }

    fn add(&mut self, other: Self) {
        self.memory_mib += other.memory_mib;
        self.tasks += other.tasks;
    }

    fn fits(self, budget: Budget) -> bool {
        budget
            .command_memory_mib
            .is_none_or(|n| n > 0 && self.memory_mib <= n)
            && budget.task_slots.is_none_or(|n| self.tasks <= n)
    }
}

impl<'a> Pool<'a> {
    pub fn new(plan: &'a Plan, initial: Budget) -> Result<Self> {
        let limit = plan
            .parallelism
            .unwrap_or(2)
            .min(plan.concurrency(initial))
            .min(plan.steps.len());
        let pool = Self {
            plan,
            initial,
            current: initial,
            active_at_sample: vec![],
            limit,
            active: vec![],
            extra: vec![0; plan.steps.len()],
        };
        for s in &plan.steps {
            ensure!(
                pool.fits(s),
                "step {} exceeds current capacity ({} millicores, {} MiB for commands, {} spare task slots)",
                s.id,
                initial.cpu_millicores,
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

    pub fn refresh(&mut self, budget: Budget) {
        self.current = budget;
        self.active_at_sample.clone_from(&self.active);
    }

    pub fn fits(&self, next: &Step) -> bool {
        let now = self.current;
        if self.active.len() >= self.limit.min(self.plan.concurrency(now)) {
            return false;
        }
        let available = self.initial.cpu_millicores.min(now.cpu_millicores);
        let mut cpu = next.cpu(available);
        // Keep a single unestimated step possible in a small container.
        let mut total = Reservation::for_step(next, if self.active.is_empty() { 0 } else { 128 });
        // The latest headroom already reflects running children. Charge it
        // once for all newer launches, including those still waiting to spawn.
        let mut fresh = total;
        for &idx in &self.active {
            let step = &self.plan.steps[idx];
            if next.exclusive.is_some() && next.exclusive == step.exclusive {
                return false;
            }
            cpu += step.cpu(available) + 1000 * self.extra[idx];
            let cost = self.cost(idx);
            total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                fresh.add(cost);
            }
        }
        cpu <= available && total.fits(self.initial) && fresh.fits(now)
    }

    /// Distribute whole spare cores only after all ready steps have reserved
    /// their minimum. Charge the extra compiler threads until their step exits.
    pub fn distribute(&mut self, pending: &[usize], elastic: &[bool]) {
        if pending.is_empty() || !pending.iter().any(|&i| elastic[i]) {
            return;
        }
        let budget = self.current;
        let cpu = budget.cpu_millicores.min(self.initial.cpu_millicores);
        let mut room = cpu;
        let mut total = Reservation {
            memory_mib: 0,
            tasks: 0,
        };
        let mut fresh = total;
        for &idx in &self.active {
            room = room.saturating_sub(self.plan.steps[idx].cpu(cpu) + 1000 * self.extra[idx]);
            let cost = self.cost(idx);
            total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                fresh.add(cost);
            }
        }
        let max = budget
            .command_parallelism
            .min(self.initial.command_parallelism);
        let extra = Reservation {
            memory_mib: EXTRA_MIB,
            tasks: 1,
        };
        for _ in 1..max {
            for &i in pending {
                if !elastic[i] {
                    continue;
                }
                total.add(extra);
                fresh.add(extra);
                if room < 1000 || !total.fits(self.initial) || !fresh.fits(budget) {
                    return;
                }
                room -= 1000;
                self.extra[i] += 1;
            }
        }
    }

    pub fn threads(&self, i: usize) -> usize {
        self.plan.steps[i].threads.unwrap_or(1) + self.extra[i]
    }

    fn cost(&self, i: usize) -> Reservation {
        let mut cost = Reservation::for_step(&self.plan.steps[i], 128);
        cost.tasks += self.extra[i] as u64;
        cost.memory_mib += self.extra[i] as u64 * EXTRA_MIB;
        cost
    }

    pub fn preview(self, deps: &[Vec<usize>]) -> Result<Value> {
        let order: Vec<_> = (0..self.plan.steps.len()).collect();
        self.ordered_preview(deps, &order)
    }

    pub fn ordered_preview(mut self, deps: &[Vec<usize>], order: &[usize]) -> Result<Value> {
        let mut done = vec![false; self.plan.steps.len()];
        let mut waves = Vec::new();
        while done.contains(&false) {
            for &i in order {
                let s = &self.plan.steps[i];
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
    fn combine_thread_reservations_and_share_new_headroom_once() {
        let plan: Plan = serde_json::from_value(json!({"parallelism":4,"steps":[
            {"id":"a","argv":["make"],"threads":6,"memory_mib":1024},
            {"id":"b","argv":["make"],"threads":6,"memory_mib":1024},
            {"id":"c","argv":["lint"],"threads":2,"memory_mib":384},
            {"id":"d","argv":["lint"],"threads":2,"memory_mib":384}
        ]}))
        .unwrap();
        let limit = Budget {
            cpu_millicores: 16_000,
            hinted_parallelism: 4,
            command_memory_mib: Some(4096),
            task_slots: Some(10),
            ..Budget::local()
        };
        let mut pool = Pool::new(&plan, limit).unwrap();
        pool.active.push(0);
        assert!(!pool.fits(&plan.steps[1]));
        pool.refresh(Budget {
            command_memory_mib: Some(512),
            task_slots: Some(4),
            ..limit
        });
        assert!(pool.fits(&plan.steps[2]));
        pool.active.push(2);
        assert!(!pool.fits(&plan.steps[3]));
        pool.refresh(Budget {
            command_memory_mib: Some(512),
            task_slots: Some(2),
            ..limit
        });
        assert!(pool.fits(&plan.steps[3]));
    }

    #[test]
    fn explicit_io_reservations_fill_fractional_cpu_without_displacing_a_build() {
        let plan: Plan = serde_json::from_value(json!({"parallelism":8,"steps":[
            {"id":"a","argv":["true"],"cpu_millicores":100,"memory_mib":16},
            {"id":"b","argv":["true"],"cpu_millicores":120,"memory_mib":32},
            {"id":"c","argv":["true"],"cpu_millicores":100,"memory_mib":16},
            {"id":"d","argv":["true"]}
        ]}))
        .unwrap();
        let limit = Budget {
            cpu_millicores: 250,
            command_parallelism: 1,
            hinted_parallelism: 4,
            command_memory_mib: Some(70),
            task_slots: Some(28),
            ..Budget::local()
        };
        let mut pool = Pool::new(&plan, limit).unwrap();
        pool.active.push(0);
        assert!(pool.fits(&plan.steps[1]));
        pool.current.hinted_parallelism = 1;
        assert!(!pool.fits(&plan.steps[1]));
        let result = Pool::new(&plan, limit)
            .unwrap()
            .preview(&vec![vec![]; 4])
            .unwrap();
        assert_eq!(result["waves"], json!([["a", "b"], ["c"], ["d"]]));
    }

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
            hinted_parallelism: 8,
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
