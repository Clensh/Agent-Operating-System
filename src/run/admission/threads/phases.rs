//! Sequential phases share one reservation. Every new CPU slot needs at
//! least one phase that can use it within both memory and task ceilings.
use super::{Cost, Pool, Reservation, Room, Target};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(in crate::run) struct PhaseCost {
    pub max: usize,
    pub mib: u64,
    pub tasks: u64,
}

impl Target {
    pub(in crate::run) fn phases(max: usize, first: u64, mut costs: Vec<PhaseCost>) -> Self {
        // Prefer a cheaper claim when several phases can use the next
        // slot. Subsequent requests still try every eligible alternative.
        costs.sort_unstable_by_key(|p| (p.mib, p.tasks));
        Self::grouped(max, first, Cost::Phases(Arc::from(costs)), false)
    }
}

impl PhaseCost {
    fn next(self, width: usize, paid: Reservation) -> Option<Reservation> {
        let n = (paid.memory_mib / self.mib).min(paid.tasks / self.tasks);
        (n < self.max.min(width) as u64).then(|| Reservation {
            memory_mib: ((n + 1) * self.mib).saturating_sub(paid.memory_mib),
            tasks: ((n + 1) * self.tasks).saturating_sub(paid.tasks),
            commands: 0,
        })
    }
}

impl Room {
    pub(super) fn fill_phases(
        &mut self,
        pool: &mut Pool<'_>,
        pending: &[usize],
        targets: &[Target],
    ) {
        // Round-robin at actual worker boundaries. Never reserve a
        // partial worker or resize a running sibling. At most eight
        // phases per pool and at most 64 workers per phase.
        loop {
            let mut placed = false;
            for &i in pending {
                let Some(g) = &targets[i].groups else {
                    continue;
                };
                let Cost::Phases(phases) = &g.cost else {
                    continue;
                };
                let mut paid = pool.extra[i];
                paid.memory_mib += g.paid_mib;
                paid.tasks += pool.plan.steps[i].tasks_per_slot();
                let width = pool.threads(i);
                let next = phases
                    .iter()
                    .filter_map(|p| p.next(width, paid))
                    .filter_map(|cost| self.check(pool, cost).ok())
                    .min_by_key(|r| (r.cost.memory_mib, r.cost.tasks));
                if let Some(charge) = next {
                    self.charge(pool, i, charge);
                    placed = true;
                }
            }
            if !placed {
                break;
            }
        }
    }
}
