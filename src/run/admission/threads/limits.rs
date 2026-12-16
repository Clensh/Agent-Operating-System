//! Limit the workers at launch and explain a constrained width.
//! A cap may have several causes. Report one constraint we can prove.
use super::{Cost, Pool, Reservation, Room, Target};

impl Target {
    fn worker_mib(&self) -> Option<u64> {
        match self.groups.as_ref()?.cost {
            Cost::Worker(mib) => Some(mib),
            _ => None,
        }
    }
}

impl Pool<'_> {
    // A quiet interval can raise one pool's width for this launch only.
    // Sibling admissions still use the rolling average.
    pub(in crate::run) fn distribute_live(
        &mut self,
        pending: &[usize],
        targets: &[Target],
        quiet: bool,
    ) -> Option<usize> {
        if quiet
            && let [i] = pending
            && self.active == pending
            && targets.get(*i).and_then(Target::worker_mib).is_some()
            && let Some(width) = self.current.quiet_worker_limit()
        {
            self.expand(pending, targets, true, width);
            return (self.threads(*i) > 1).then_some(*i);
        }
        self.distribute(pending, targets);
        None
    }

    pub(in crate::run) fn worker_limit(
        &self,
        i: usize,
        targets: &[Target],
    ) -> Option<&'static str> {
        let target = targets.get(i)?;
        let mib = target.worker_mib()?;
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
