//! Account for the actual memory added by each new execution slot.
//! Commands, discovery and fixture builders may use compiler threads.
use super::{Pool, Reservation};
mod limits;

const COMPILER_MIB: u64 = 384;

#[derive(Clone, Copy)]
pub(in crate::run) struct Allocation {
    pub threads: usize,
    pub memory_mib: u64,
    pub overlap_cpu_percent: Option<u32>,
    pub pair_millicores: Option<u16>,
}

#[derive(Default)]
pub(in crate::run) struct ThreadPlan {
    pub targets: Vec<Target>,
    pub early: Option<(usize, Vec<Target>)>,
}

#[derive(Clone)]
pub(in crate::run) struct Target {
    pub max: usize,
    pub(super) command: bool,
    pub expected_ms: Option<u64>,
    pub waited: bool,
    groups: Option<Groups>,
}

#[derive(Clone)]
struct Groups {
    paid_mib: u64,
    cost: Cost,
    adaptive: bool,
}

#[derive(Clone)]
enum Cost {
    Worker(u64),
    Same(u64),
    Mixed(std::sync::Arc<[[u64; 3]]>),
}

impl Target {
    pub fn build(max: usize) -> Self {
        Self {
            max,
            command: false,
            expected_ms: None,
            waited: false,
            groups: None,
        }
    }

    pub fn can_wait(&self, step: &super::Step) -> bool {
        self.command && step.automatic_cpu()
    }

    pub fn command() -> Self {
        Self {
            command: true,
            ..Self::build(1)
        }
    }

    pub fn workers(max: usize, worker_mib: u64) -> Self {
        Self::grouped(max, worker_mib, Cost::Worker(worker_mib), false)
    }

    pub fn suite(max: usize, paid_mib: u64, per_group_mib: u64, adaptive: bool) -> Self {
        Self::grouped(max, paid_mib, Cost::Same(per_group_mib), adaptive)
    }

    fn grouped(max: usize, paid_mib: u64, cost: Cost, adaptive: bool) -> Self {
        Self {
            groups: Some(Groups {
                paid_mib,
                cost,
                adaptive,
            }),
            ..Self::build(max)
        }
    }

    /// Try room for any n groups, the largest with small companions,
    /// then the n smallest. Store only the widths this step could use.
    /// The dispatcher still checks each actual combination at launch.
    pub fn mixed(max: usize, paid_mib: u64, costs: &[u64], adaptive: bool) -> Self {
        let mut sizes = costs.to_vec();
        sizes.sort_unstable();
        let max = max.min(sizes.len());
        let largest = sizes[sizes.len() - 1];
        let (mut light, mut heavy) = (0, 0);
        let rows = sizes
            .iter()
            .zip(sizes.iter().rev())
            .take(max)
            .map(|(&small, &big)| {
                let companion = largest + light;
                light += small;
                heavy += big;
                [heavy, companion, light]
            })
            .collect();
        Self::grouped(max, paid_mib, Cost::Mixed(rows), adaptive)
    }

    fn extra_mib(&self, n: usize) -> [u64; 3] {
        let Some(g) = &self.groups else {
            return [(n - 1) as u64 * COMPILER_MIB; 3];
        };
        let options = match &g.cost {
            Cost::Same(mib) | Cost::Worker(mib) => [n as u64 * mib; 3],
            Cost::Mixed(rows) => rows[n - 1],
        };
        options.map(|mib| mib.saturating_sub(g.paid_mib))
    }
}

struct Room {
    cpu: usize,
    total: Reservation,
    fresh: Reservation,
}

impl Room {
    fn expand_slot(
        &mut self,
        pool: &mut Pool<'_>,
        i: usize,
        target: &Target,
        width: usize,
        loan: Option<u64>,
    ) -> bool {
        let mut last = None;
        for wanted in target.extra_mib(width) {
            if Some(wanted) == last || loan.is_some_and(|cap| wanted > cap) {
                continue;
            }
            last = Some(wanted);
            let cost = Reservation {
                memory_mib: wanted.saturating_sub(pool.extra[i].memory_mib),
                tasks: u64::from(loan.is_none()) * pool.plan.steps[i].tasks_per_slot(),
                // Extra compiler threads don't take command permits.
                commands: usize::from(loan.is_none() && target.groups.is_some()),
            };
            if self.charge(pool, i, cost) {
                return true;
            }
        }
        false
    }

    fn charge(&mut self, pool: &mut Pool<'_>, i: usize, cost: Reservation) -> bool {
        let Ok((total, fresh)) = self.check(pool, cost) else {
            return false;
        };
        self.total = total;
        self.fresh = fresh;
        pool.extra[i].add(cost);
        true
    }
}

impl Pool<'_> {
    pub fn before(&mut self, step: usize, pending: &[usize], policy: &ThreadPlan) {
        if let Some((at, targets)) = &policy.early
            && *at == step
        {
            self.expand(pending, targets, false, self.current.hinted_parallelism);
        }
    }

    pub fn distribute(&mut self, pending: &[usize], targets: &[Target]) {
        self.expand(pending, targets, true, self.current.hinted_parallelism);
    }

    fn room(&self) -> Room {
        let cpu = self.capacity(
            self.active
                .iter()
                .all(|&i| self.plan.steps[i].automatic_cpu()),
        );
        let mut room = Room {
            cpu,
            total: Reservation::default(),
            fresh: Reservation::default(),
        };
        for &idx in &self.active {
            room.cpu = room.cpu.saturating_sub(self.active_cpu(idx, cpu));
            let cost = self.cost(idx);
            room.total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                room.fresh.add(cost);
            }
        }
        room
    }

    fn expand(
        &mut self,
        pending: &[usize],
        targets: &[Target],
        final_pass: bool,
        hinted_parallelism: usize,
    ) {
        if targets.is_empty() || !pending.iter().any(|&i| targets[i].max > 1) {
            return;
        }
        let mut room = self.room();
        let commands = self.current.command_parallelism;
        let limits = crate::system::Budget {
            hinted_parallelism,
            ..self.current
        };
        let groups = limits.group_parallelism();
        // A pool with an explicit CPU share can place more waiting workers
        // than whole CPUs. Keep the pressure, task and memory ceiling.
        let hinted = limits.hints_after(self.initial);
        for _ in 1..commands.max(groups).max(hinted) {
            let mut placed = false;
            for &i in pending {
                let n = self.threads(i);
                let share = self.plan.steps[i].slot_share();
                let unit = share.unwrap_or(1000);
                let max = if share.is_some() {
                    hinted
                } else if targets[i].groups.is_some() {
                    groups
                } else {
                    commands
                };
                if room.cpu < unit || n >= targets[i].max.min(max) {
                    continue;
                }
                if room.expand_slot(self, i, &targets[i], n + 1, None) {
                    room.cpu -= unit;
                    placed = true;
                }
            }
            if !placed {
                break;
            }
        }
        if !final_pass {
            return;
        }
        // Only after admitting the real CPU slots, retain room for measured
        // waits. A loan cannot exceed the previous compiler allowance.
        for &i in pending {
            let target = &targets[i];
            if !target.groups.as_ref().is_some_and(|g| g.adaptive) {
                continue;
            }
            let n = self.threads(i);
            let ceiling = (n - 1) as u64 * COMPILER_MIB;
            for width in n + 1..=target.max.min(n * 4).min(self.command_limit()) {
                if !room.expand_slot(self, i, target, width, Some(ceiling)) {
                    break;
                }
            }
        }
    }

    // A short leaf can outlive the suite that made room for it. If only
    // such leaves stand between a preferred build and its next CPU, let
    // them drain. The compiler cannot change its width once launched.
    pub fn checks_before_build<'a>(
        &self,
        i: usize,
        remaining: &'a [usize],
        policy: &ThreadPlan,
    ) -> Option<&'a [usize]> {
        let (at, targets) = policy.early.as_ref()?;
        let target = &targets[i];
        if self.active.is_empty() || target.max <= 1 {
            return None;
        }
        let cpus = self.capacity(true) / 1000;
        let width = cpus.saturating_sub(self.active.len()).max(1) + 1;
        let limit = if target.groups.is_some() {
            self.current.group_parallelism().min(self.command_limit())
        } else {
            self.current.command_parallelism
        };
        if width > target.max.min(cpus).min(limit) {
            return None;
        }
        let mut cost = self.cost(i);
        cost.tasks += (width - 1) as u64 * self.plan.steps[i].tasks_per_slot();
        let [_, _, minimum] = target.extra_mib(width);
        cost.memory_mib += minimum;
        if !cost.fits(self.initial) {
            return None;
        }
        let first = remaining.iter().position(|v| v == at)?;
        let checks = &remaining[first..];
        self.active
            .iter()
            .all(|index| checks.contains(index))
            .then_some(checks)
    }

    // Only the additional slots of an automatic suite can be returned.
    // Keep its declared resources, all memory and the exclusive lock until
    // the whole step finishes. Compiler slots have no command charge.
    pub fn release_groups(&mut self, i: usize, remaining: usize) -> bool {
        let extra = &mut self.extra[i];
        let keep = remaining.saturating_sub(1);
        if extra.tasks as usize <= keep {
            return false;
        }
        extra.tasks = keep as u64;
        extra.commands = extra.commands.min(keep);
        true
    }

    fn extra_slots(&self, i: usize) -> usize {
        // Several descendant tasks can belong to one external worker.
        // Its command permit, unlike its task charge, always counts once.
        if self.plan.steps[i].worker_tasks.is_some() {
            self.extra[i].commands
        } else {
            self.extra[i].tasks as usize
        }
    }

    pub(super) fn active_cpu(&self, i: usize, available: usize) -> usize {
        let step = &self.plan.steps[i];
        step.cpu(available) + self.extra_slots(i) * step.slot_share().unwrap_or(1000)
    }

    pub fn threads(&self, i: usize) -> usize {
        self.plan.steps[i].threads.unwrap_or(1) + self.extra_slots(i)
    }

    pub fn allocation(&self, i: usize) -> Allocation {
        Allocation {
            threads: self.threads(i),
            memory_mib: self.cost(i).memory_mib,
            overlap_cpu_percent: None,
            pair_millicores: self
                .initial
                .pair_millicores()
                .filter(|s| self.current.pair_millicores() == Some(*s)),
        }
    }
}
