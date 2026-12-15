//! Account for the actual memory added by each new execution slot.
//! Commands, discovery and fixture builders may use compiler threads.
use super::{Pool, Reservation};

const COMPILER_MIB: u64 = 384;

#[derive(Clone, Copy)]
pub(in crate::run) struct Allocation {
    pub threads: usize,
    pub memory_mib: u64,
}

#[derive(Default)]
pub(in crate::run) struct ThreadPlan {
    pub targets: Vec<Target>,
    pub early: Option<(usize, Vec<Target>)>,
}

#[derive(Clone, Copy)]
pub(in crate::run) struct Target {
    pub max: usize,
    groups: Option<Groups>,
}

#[derive(Clone, Copy)]
struct Groups {
    paid_mib: u64,
    per_group_mib: u64,
    adaptive: bool,
}

impl Target {
    pub fn build(max: usize) -> Self {
        Self { max, groups: None }
    }

    pub fn suite(max: usize, paid_mib: u64, per_group_mib: u64, adaptive: bool) -> Self {
        Self {
            max,
            groups: Some(Groups {
                paid_mib,
                per_group_mib,
                adaptive,
            }),
        }
    }

    fn extra_mib(self, n: usize) -> u64 {
        match self.groups {
            Some(g) => (n as u64 * g.per_group_mib).saturating_sub(g.paid_mib),
            None => (n - 1) as u64 * COMPILER_MIB,
        }
    }
}

struct Room {
    cpu: usize,
    total: Reservation,
    fresh: Reservation,
}

impl Room {
    fn charge(&mut self, pool: &mut Pool<'_>, i: usize, cost: Reservation) -> bool {
        let mut total = self.total;
        let mut fresh = self.fresh;
        total.add(cost);
        fresh.add(cost);
        if total.commands > pool.command_limit()
            || !total.fits(pool.initial)
            || !fresh.fits(pool.current)
        {
            return false;
        }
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
            self.expand(pending, targets, false);
        }
    }

    pub fn distribute(&mut self, pending: &[usize], targets: &[Target]) {
        self.expand(pending, targets, true);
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
            room.cpu = room.cpu.saturating_sub(
                self.plan.steps[idx].cpu(cpu) + 1000 * self.extra[idx].tasks as usize,
            );
            let cost = self.cost(idx);
            room.total.add(cost);
            if !self.active_at_sample.contains(&idx) {
                room.fresh.add(cost);
            }
        }
        room
    }

    fn expand(&mut self, pending: &[usize], targets: &[Target], final_pass: bool) {
        if targets.is_empty() || !pending.iter().any(|&i| targets[i].max > 1) {
            return;
        }
        let mut room = self.room();
        let max = self.current.command_parallelism;
        for _ in 1..max {
            let mut placed = false;
            for &i in pending {
                let n = self.threads(i);
                if room.cpu < 1000 || n >= targets[i].max.min(max) {
                    continue;
                }
                let cost = Reservation {
                    memory_mib: targets[i].extra_mib(n + 1) - self.extra[i].memory_mib,
                    tasks: 1,
                    // Another test group takes a command permit. Another
                    // thread inside the same compiler does not.
                    commands: usize::from(targets[i].groups.is_some()),
                };
                // A compiler may be too expensive while a small test fits.
                if room.charge(self, i, cost) {
                    room.cpu -= 1000;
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
            let target = targets[i];
            if !target.groups.is_some_and(|g| g.adaptive) {
                continue;
            }
            let n = self.threads(i);
            let ceiling = (n - 1) as u64 * COMPILER_MIB;
            for width in n + 1..=target.max.min(n * 4).min(self.command_limit()) {
                let wanted = target.extra_mib(width);
                if wanted <= self.extra[i].memory_mib {
                    continue;
                }
                let more = Reservation {
                    memory_mib: wanted - self.extra[i].memory_mib,
                    ..Reservation::default()
                };
                if wanted > ceiling || !room.charge(self, i, more) {
                    break;
                }
            }
        }
    }

    pub fn threads(&self, i: usize) -> usize {
        self.plan.steps[i].threads.unwrap_or(1) + self.extra[i].tasks as usize
    }

    pub fn allocation(&self, i: usize) -> Allocation {
        Allocation {
            threads: self.threads(i),
            memory_mib: self.cost(i).memory_mib,
        }
    }
}
