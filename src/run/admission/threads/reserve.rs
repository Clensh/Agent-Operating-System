//! Additional resources beyond the first worker, already paid by the step.
//! A memory estimate and a task estimate always belong to the same option.
use super::{COMPILER_MIB, Charge, Cost, Pool, Reservation, Room, Target};

impl Target {
    pub(super) fn options(&self, n: usize, first_tasks: u64) -> impl Iterator<Item = Reservation> {
        let groups = self.groups.as_ref();
        let paid = groups.map_or(0, |g| g.paid_mib);
        let mut phases = &[][..];
        let workers = n as u64;
        let (sizes, len) = match groups.map(|g| &g.cost) {
            None => ([(workers - 1) * COMPILER_MIB; 3], 1),
            Some(Cost::Same(mib) | Cost::Worker(mib)) => ([workers * mib; 3], 1),
            Some(Cost::Mixed(rows)) => (rows[n - 1], 3),
            Some(Cost::Phases(costs)) => {
                phases = costs.as_ref();
                ([0; 3], 0)
            }
        };
        let single = sizes.into_iter().take(len).map(move |size| Reservation {
            memory_mib: size.saturating_sub(paid),
            tasks: (workers - 1) * first_tasks,
            commands: 0,
        });
        let sequential = phases
            .iter()
            .filter(move |p| p.max >= n)
            .map(move |p| Reservation {
                memory_mib: (workers * p.mib).saturating_sub(paid),
                tasks: (workers * p.tasks).saturating_sub(first_tasks),
                commands: 0,
            });
        single.chain(sequential)
    }
}

impl Room {
    // Use this same probe to explain an unfilled slot in the plan.
    pub(super) fn next_slot(
        &self,
        pool: &Pool<'_>,
        i: usize,
        target: &Target,
        width: usize,
        loan: Option<u64>,
    ) -> Result<Charge, &'static str> {
        let mut reason = "memory";
        let mut last = None;
        for wanted in target.options(width, pool.plan.steps[i].tasks_per_slot()) {
            let pair = (wanted.memory_mib, wanted.tasks);
            if Some(pair) == last || loan.is_some_and(|cap| wanted.memory_mib > cap) {
                continue;
            }
            last = Some(pair);
            let cost = Reservation {
                memory_mib: wanted.memory_mib.saturating_sub(pool.extra[i].memory_mib),
                tasks: if loan.is_some() {
                    0
                } else {
                    wanted.tasks.saturating_sub(pool.extra[i].tasks)
                },
                // Extra compiler threads don't take command permits.
                commands: usize::from(loan.is_none() && target.groups.is_some()),
            };
            match self.check(pool, cost) {
                Ok(charge) => return Ok(charge),
                Err(shortage) => reason = shortage,
            }
        }
        Err(reason)
    }

    pub(super) fn expand_slot(
        &mut self,
        pool: &mut Pool<'_>,
        i: usize,
        target: &Target,
        width: usize,
        loan: Option<u64>,
    ) -> bool {
        let Ok(charge) = self.next_slot(pool, i, target, width, loan) else {
            return false;
        };
        self.charge(pool, i, charge);
        true
    }

    pub(super) fn charge(&mut self, pool: &mut Pool<'_>, i: usize, charge: Charge) {
        self.total = charge.total;
        self.fresh = charge.fresh;
        pool.extra[i].add(charge.cost);
    }
}
