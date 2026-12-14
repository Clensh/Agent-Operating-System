//! Validate all reservations before starting a command. Share a resource
//! model between preview and execution, without pretending a hint is a limit.
use super::{Plan, Step};
use crate::system::Budget;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::process::Command;

pub(super) const DEFAULT_MIB: u64 = 128;
pub(super) const EXTRA_MIB: u64 = 384;

pub(super) fn label(value: &str) -> bool {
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

    fn automatic_cpu(&self) -> bool {
        self.cpu_millicores.is_none() && self.threads.is_none()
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
    fn launch_limit(&self, budget: Budget) -> usize {
        self.parallelism
            .unwrap_or(2)
            .min(self.concurrency(budget))
            .min(self.steps.len())
    }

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

/// An ordinary command graph has no scalable steps. CI may request a first
/// allocation before a short tail of independent checks, then share leftovers.
#[derive(Default)]
pub(super) struct ThreadPlan {
    pub targets: Vec<usize>,
    pub early: Option<(usize, Vec<usize>)>,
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
        let limit = plan.launch_limit(initial);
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
        // A transient stall at launch must not serialize later steps for
        // the lifetime of the graph. Every admission still charges both
        // the original resource envelope and the latest spare capacity.
        self.limit = self.limit.max(self.plan.launch_limit(budget));
        self.active_at_sample.clone_from(&self.active);
    }

    // A kernel quota limits CPU time, not the number of runnable tasks.
    // Backfill the fraction only when no step has promised a CPU reservation.
    fn capacity(&self, automatic: bool) -> usize {
        let n = self.initial.cpu_millicores.min(self.current.cpu_millicores);
        if automatic && self.initial.share_cpu_remainder && self.current.share_cpu_remainder {
            n.next_multiple_of(1000)
        } else {
            n
        }
    }

    pub fn fits(&self, next: &Step) -> bool {
        let now = self.current;
        if self.active.len() >= self.limit.min(self.plan.concurrency(now)) {
            return false;
        }
        let available = self.capacity(false);
        let mut automatic = next.automatic_cpu();
        let mut cpu = next.cpu(available);
        // Keep a single unestimated step possible in a small container.
        let mut total = Reservation::for_step(
            next,
            if self.active.is_empty() {
                0
            } else {
                DEFAULT_MIB
            },
        );
        // The latest headroom already reflects running children. Charge it
        // once for all newer launches, including those still waiting to spawn.
        let mut fresh = total;
        for &idx in &self.active {
            let step = &self.plan.steps[idx];
            if next.exclusive.is_some() && next.exclusive == step.exclusive {
                return false;
            }
            automatic &= step.automatic_cpu();
            cpu += step.cpu(available) + 1000 * self.extra[idx];
            let cost = self.cost(idx);
            total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                fresh.add(cost);
            }
        }
        cpu <= self.capacity(automatic) && total.fits(self.initial) && fresh.fits(now)
    }

    pub fn before(&mut self, step: usize, pending: &[usize], policy: &ThreadPlan) {
        if let Some((at, targets)) = &policy.early
            && *at == step
        {
            self.distribute(pending, targets);
        }
    }

    /// Charge every additional compiler thread until its step exits.
    pub fn distribute(&mut self, pending: &[usize], targets: &[usize]) {
        if targets.is_empty() || !pending.iter().any(|&i| targets[i] > self.threads(i)) {
            return;
        }
        let budget = self.current;
        let cpu = self.capacity(
            self.active
                .iter()
                .all(|&i| self.plan.steps[i].automatic_cpu()),
        );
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
        // CPU, memory and tasks above are still capped by the first
        // sample. Only the pressure-based thread count may recover.
        let max = budget.command_parallelism;
        let extra = Reservation {
            memory_mib: EXTRA_MIB,
            tasks: 1,
        };
        for _ in 1..max {
            let mut placed = false;
            for &i in pending {
                if self.threads(i) >= targets[i].min(max) {
                    continue;
                }
                total.add(extra);
                fresh.add(extra);
                if room < 1000 || !total.fits(self.initial) || !fresh.fits(budget) {
                    return;
                }
                room -= 1000;
                self.extra[i] += 1;
                placed = true;
            }
            if !placed {
                break;
            }
        }
    }

    pub fn threads(&self, i: usize) -> usize {
        self.plan.steps[i].threads.unwrap_or(1) + self.extra[i]
    }

    fn cost(&self, i: usize) -> Reservation {
        let mut cost = Reservation::for_step(&self.plan.steps[i], DEFAULT_MIB);
        cost.tasks += self.extra[i] as u64;
        cost.memory_mib += self.extra[i] as u64 * EXTRA_MIB;
        cost
    }

    pub fn preview(self, deps: &[Vec<usize>]) -> Result<Value> {
        let order: Vec<_> = (0..self.plan.steps.len()).collect();
        self.ordered_preview(deps, &order, &ThreadPlan::default())
    }

    pub fn ordered_preview(
        mut self,
        deps: &[Vec<usize>],
        order: &[usize],
        policy: &ThreadPlan,
    ) -> Result<Value> {
        let mut done = vec![false; self.plan.steps.len()];
        let mut waves = Vec::new();
        let mut allocation = serde_json::Map::new();
        let mut pending = Vec::with_capacity(self.limit);
        while done.contains(&false) {
            pending.clear();
            for &i in order {
                self.before(i, &pending, policy);
                let s = &self.plan.steps[i];
                if !done[i] && deps[i].iter().all(|&d| done[d]) && self.fits(s) {
                    self.active.push(i);
                    pending.push(i);
                }
            }
            self.distribute(&pending, &policy.targets);
            if !policy.targets.is_empty() {
                for &i in &pending {
                    allocation.insert(self.plan.steps[i].id.clone(), json!(self.threads(i)));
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
            json!({"preview":true,"parallelism":self.limit,"budget":self.initial,"waves":waves,"thread_plan":allocation,
            "note":"No commands executed. Waves assume equal durations. Actual launches follow completion, limits and failure propagation."}),
        )
    }
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;
