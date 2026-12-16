//! Explain one additional worker at the point where its width freezes.
//! A cap may have several causes. Report one constraint we can prove.
use super::{Cost, Pool, Reservation, Room, Target};

impl Pool<'_> {
    pub(in crate::run) fn worker_limit(
        &self,
        i: usize,
        targets: &[Target],
    ) -> Option<&'static str> {
        let target = targets.get(i)?;
        let Cost::Worker(mib) = target.groups.as_ref()?.cost else {
            return None;
        };
        let count = self.threads(i);
        if count >= target.max {
            return None;
        }
        if count >= self.command_limit() {
            return Some("parallelism");
        }
        if let Some(reason) = self.current.pressure_limit() {
            return Some(reason);
        }
        let room = self.room();
        if room.cpu < self.plan.steps[i].slot_share().unwrap_or(1000) {
            return Some("cpu");
        }
        let extra = Reservation {
            memory_mib: mib,
            tasks: self.plan.steps[i].tasks_per_slot(),
            commands: 1,
        };
        if let Err(reason) = room.check(self, extra) {
            return Some(reason);
        }
        // The global process and memory floor can be tighter than a
        // small explicit estimate even if all the raw counters fit.
        (count >= self.current.hints_after(self.initial)).then_some("headroom")
    }
}

impl Room {
    pub(super) fn check(
        &self,
        pool: &Pool<'_>,
        cost: Reservation,
    ) -> Result<(Reservation, Reservation), &'static str> {
        let mut total = self.total;
        let mut fresh = self.fresh;
        total.add(cost);
        fresh.add(cost);
        if total.commands > pool.command_limit() {
            return Err("parallelism");
        }
        if let Some(reason) = total
            .shortage(pool.initial)
            .or_else(|| fresh.shortage(pool.current))
        {
            return Err(reason);
        }
        Ok((total, fresh))
    }
}
