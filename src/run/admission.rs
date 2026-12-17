//! Validate all reservations before starting a command. Share a resource
//! model between preview and execution, without pretending a hint is a limit.
mod environment;
mod threads;
use super::{Plan, Step};
use crate::system::Budget;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
pub(super) use threads::{Allocation, PhaseCost, Target, ThreadPlan};
use tokio::process::Command;

pub(super) const DEFAULT_MIB: u64 = 128;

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

    fn slot_share(&self) -> Option<usize> {
        self.cpu_millicores.or(self.worker_share)
    }

    fn automatic_cpu(&self) -> bool {
        self.slot_share().is_none() && self.threads.is_none()
    }

    fn tasks_per_slot(&self) -> u64 {
        self.worker_tasks.map_or(1, |n| u64::from(n.get()))
    }

    fn cpu(&self, available: usize) -> usize {
        self.cpu_millicores
            .unwrap_or_else(|| match self.threads.unwrap_or(1) {
                // Scaling hints must never make the sole worker inadmissible
                // if the current quota is smaller than the learned share.
                1 => available.min(self.slot_share().unwrap_or(1000)),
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
        environment::configure(cmd, n);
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

pub(super) struct Pool<'a> {
    plan: &'a Plan,
    initial: Budget,
    current: Budget,
    active_at_sample: Vec<usize>,
    pub limit: usize,
    pub active: Vec<usize>,
    extra: Vec<Reservation>,
}

#[derive(Clone, Copy, Default)]
struct Reservation {
    memory_mib: u64,
    tasks: u64,
    commands: usize,
}

impl Reservation {
    fn for_step(step: &Step, default_mib: u64) -> Self {
        Self {
            memory_mib: step.memory_mib.unwrap_or(default_mib),
            tasks: u64::from(step.coordinator_tasks)
                + step.threads.unwrap_or(1) as u64 * step.tasks_per_slot(),
            commands: 1,
        }
    }

    fn add(&mut self, other: Self) {
        self.memory_mib += other.memory_mib;
        self.tasks += other.tasks;
        self.commands += other.commands;
    }

    fn shortage(self, budget: Budget) -> Option<&'static str> {
        if budget
            .command_memory_mib
            .is_some_and(|n| n == 0 || self.memory_mib > n)
        {
            Some("memory")
        } else if budget.task_slots.is_some_and(|n| self.tasks > n) {
            Some("tasks")
        } else {
            None
        }
    }

    fn fits(self, budget: Budget) -> bool {
        self.shortage(budget).is_none()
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
            extra: vec![Reservation::default(); plan.steps.len()],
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
        if automatic && self.current.shares_after(self.initial) {
            n.next_multiple_of(1000)
        } else {
            n
        }
    }

    pub fn subcore_gap_us(&self) -> Option<u64> {
        self.current.subcore_gap_us
    }

    pub fn shares_remainder(&self) -> bool {
        self.capacity(true) > self.capacity(false)
    }

    fn command_limit(&self) -> usize {
        self.plan.parallelism.unwrap_or(2)
    }

    pub fn fits(&self, next: &Step) -> bool {
        self.fits_with(next, false, None)
    }

    // True when a step would fit the initial envelope alongside active steps
    // and is only held back by a transient live capacity or pressure dip.
    pub fn held_by_live_pressure(&self, next: &Step) -> bool {
        if self.active.len() >= self.limit {
            return false;
        }
        let available = self.initial.cpu_millicores;
        let mut automatic = next.automatic_cpu();
        let mut cpu = next.cpu(available);
        let mut total = Reservation::for_step(
            next,
            if self.active.is_empty() {
                0
            } else {
                DEFAULT_MIB
            },
        );
        for &idx in &self.active {
            let step = &self.plan.steps[idx];
            if next.exclusive.is_some() && next.exclusive == step.exclusive {
                return false;
            }
            automatic &= step.automatic_cpu();
            cpu += self.active_cpu(idx, available);
            total.add(self.cost(idx));
        }
        let initial_cap = if automatic && self.initial.shares_after(self.initial) {
            available.next_multiple_of(1000)
        } else {
            available
        };
        cpu <= initial_cap && total.commands <= self.command_limit() && total.fits(self.initial)
    }

    // Look ahead one eligible waiter without mutating reservations.
    // The full check runs again against live capacity before any launch.
    pub fn room_after(&self, first: usize, next: usize) -> bool {
        self.fits_with(&self.plan.steps[next], true, Some(first))
    }

    fn fits_with(&self, next: &Step, overlap: bool, pending: Option<usize>) -> bool {
        let now = self.current;
        let limit = if overlap {
            now.hints_after(self.initial)
        } else {
            self.limit.min(self.plan.concurrency(now))
        };
        if self.active.len() + usize::from(pending.is_some()) >= limit {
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
        for idx in self.active.iter().copied().chain(pending) {
            let step = &self.plan.steps[idx];
            if next.exclusive.is_some() && next.exclusive == step.exclusive {
                return false;
            }
            automatic &= step.automatic_cpu();
            cpu += self.active_cpu(idx, available);
            let cost = self.cost(idx);
            total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                fresh.add(cost);
            }
        }
        (cpu <= self.capacity(automatic) || (overlap && automatic))
            && total.commands <= self.command_limit()
            && total.fits(self.initial)
            && fresh.fits(now)
    }

    // A measurement may lend CPU time, never an explicit reservation,
    // a compiler thread, a command permit or memory held by a waiter.
    pub fn idle_quota(&self, targets: &[Target]) -> Option<usize> {
        let cpu = self.capacity(false);
        let width = (self.capacity(true) / 1000).max(1);
        // Even confirmed waits can wake together. Keep the ceiling lower
        // below half a core. The graph and live resource limits also apply.
        let limit = if cpu < 500 { 4 } else { (width * 4).max(8) };
        (cpu >= 250
            && self.active.len() >= width
            && self.active.len() < limit.min(self.command_limit())
            && self.initial.command_memory_mib.is_some()
            && self.current.command_memory_mib.is_some()
            && self.current.io_pressure_10s <= 5.
            && self.current.memory_pressure_10s <= 2.
            && self.active.iter().all(|&i| {
                targets
                    .get(i)
                    .is_some_and(|t| t.can_wait(&self.plan.steps[i]))
            }))
        .then_some(cpu)
    }

    pub fn can_overlap(&self, i: usize, targets: &[Target]) -> bool {
        targets[i].can_wait(&self.plan.steps[i]) && self.fits_with(&self.plan.steps[i], true, None)
    }

    fn cost(&self, i: usize) -> Reservation {
        let mut cost = Reservation::for_step(&self.plan.steps[i], DEFAULT_MIB);
        cost.add(self.extra[i]);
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
        let mut memory = serde_json::Map::new();
        let mut tasks = serde_json::Map::new();
        let mut limits = serde_json::Map::new();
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
                    let id = &self.plan.steps[i].id;
                    let grant = self.allocation(i);
                    allocation.insert(id.clone(), json!(grant.threads));
                    memory.insert(id.clone(), json!(grant.memory_mib));
                    if self.plan.steps[i].worker_tasks.is_some() {
                        tasks.insert(id.clone(), json!(grant.tasks));
                    }
                    if let Some(reason) = self.worker_limit(i, &policy.targets) {
                        limits.insert(id.clone(), json!(reason));
                    }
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
        let mut result = json!({
            "preview":true, "parallelism":self.limit, "budget":self.initial,
            "waves":waves, "thread_plan":allocation, "memory_plan_mib":memory,
            "note":"No commands executed. Waves assume equal durations. Actual launches follow completion, limits and failure propagation."
        });
        if !tasks.is_empty() {
            result["task_plan"] = Value::Object(tasks);
        }
        if !limits.is_empty() {
            result["worker_limits"] = Value::Object(limits);
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;
