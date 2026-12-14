//! Sample only while work is waiting. A slow or blocked test can lend its
//! CPU time without giving up memory, process slots or its position on disk.
use super::spec::Suite;
use crate::{
    run::admission::EXTRA_MIB,
    system::{Budget, IoWindow},
};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

const QUICK: Duration = Duration::from_millis(40);
const STEADY: Duration = Duration::from_millis(250);

pub(super) struct Lanes {
    base: usize,
    requested: usize,
    ceiling: usize,
    cost: u64,
    allowed: usize,
    pair_cap: usize,
    previous: Instant,
    interval: Duration,
    sample: Option<crate::system::CpuSample>,
    stalls: IoWindow,
    solo: bool,
    io_constrained: bool,
    pub recoveries: usize,
    pub increases: usize,
}

impl Lanes {
    pub fn new(
        suite: &Suite,
        threads: usize,
        elastic: bool,
        step_memory: u64,
        scratch: u64,
        count: usize,
    ) -> Result<Self> {
        let mut stalls = IoWindow::default();
        let (budget, _) = Budget::tests(&mut stalls);
        let cost = suite.case_memory_mib;
        let reserved = step_memory + (threads as u64 - 1) * EXTRA_MIB - scratch;
        let cap = suite
            .max_parallelism
            .unwrap_or(64)
            .min(count)
            .min((reserved / cost) as usize);
        // Keep the reservation separate from the transient admission cap.
        // A slow sample during discovery must not freeze the suite at one.
        let base = threads.min(cap);
        let may_lend = elastic && suite.adaptive.unwrap_or(true) && budget.cpu_millicores >= 1000;
        let ceiling = if may_lend { cap.min(base * 3) } else { base };
        let sample = (ceiling > base)
            .then(crate::system::CpuSample::start)
            .flatten();
        let mut this = Self {
            base,
            requested: base,
            ceiling,
            cost,
            allowed: base,
            pair_cap: 0,
            previous: Instant::now(),
            interval: if sample.is_some() { QUICK } else { STEADY },
            sample,
            stalls,
            solo: false,
            io_constrained: budget.io_pressure_10s > 5.,
            recoveries: 0,
            increases: 0,
        };
        this.cap(budget, 0, true)?;
        Ok(this)
    }

    pub fn pairing_width(&self) -> usize {
        if self.sample.is_some() { self.base } else { 0 }
    }

    pub fn allowed(&self, pairs: usize) -> usize {
        self.allowed.max((self.base + pairs).min(self.pair_cap))
    }

    pub fn refresh(&mut self, active: usize, running_before_wake: usize, solo: bool) -> Result<()> {
        if solo && !self.solo && self.sample.is_some() {
            self.solo = true;
            if running_before_wake > 0 {
                // Start a clean sample on the last peer's exit. Including
                // its CPU time could hide the spare core for another 250 ms.
                self.sample = crate::system::CpuSample::start();
                self.previous = Instant::now();
            }
            self.interval = QUICK;
        }
        if self.previous.elapsed() >= self.interval || (active == 0 && self.allowed == 0) {
            let (budget, recovered) = Budget::tests(&mut self.stalls);
            // While another step owns CPU, measure against our reservation.
            // Once it finishes, a busy group using one of two available
            // cores is only at half capacity. Expansion still needs measured
            // slack, a command permit and memory for every additional group.
            let capacity = if solo {
                self.ceiling.min(budget.command_parallelism).max(self.base)
            } else {
                self.base
            };
            let cap_millis = budget.cpu_millicores.min(capacity * 1000);
            let load = self
                .sample
                .as_mut()
                .and_then(|meter| meter.read(cap_millis))
                .unwrap_or_default();
            self.previous = Instant::now();
            let previous = self.requested;
            let pressure = budget.io_pressure_10s > 5. || budget.memory_pressure_10s > 2.;
            // After a pressure-limited launch, two working threads can
            // saturate two CPUs. Retain the recovered width until capacity
            // shrinks or a live sample indicates contention.
            let floor = if !pressure && load.percent.is_some() {
                capacity.min(previous)
            } else {
                self.base
            };
            self.requested = target(
                floor,
                self.ceiling,
                self.requested,
                load.percent,
                running_before_wake >= self.allowed && self.allowed >= self.requested,
                pressure,
            );
            self.interval = if self.requested > previous {
                self.increases += 1;
                QUICK
            } else if self.requested == self.base && !pressure {
                STEADY
            } else {
                Duration::from_millis(100)
            };
            let old = self.allowed;
            self.cap(budget, active, load.can_pair)?;
            // Count a transition out of a pressure cap only once. More
            // loans under the same quiet window are ordinary increases.
            if self.io_constrained && recovered && self.allowed > old {
                self.recoveries += 1;
            }
            self.io_constrained = budget.io_pressure_10s > 5.;
        }
        Ok(())
    }

    // Only poll between completions if a new sample could add a process.
    pub fn wake_after(&self) -> Option<Duration> {
        (self.allowed < self.base || (self.sample.is_some() && self.allowed < self.ceiling))
            .then(|| self.interval.saturating_sub(self.previous.elapsed()))
    }

    fn cap(&mut self, b: Budget, active: usize, reliable: bool) -> Result<()> {
        let free = b
            .command_memory_mib
            .map_or(self.ceiling, |m| (m / self.cost) as usize);
        let default = self.base.min(b.command_parallelism);
        let goal = if default < self.base || b.cpu_millicores < 1000 {
            default
        } else {
            self.requested
        };
        let room = self.ceiling.min(active + free).min(b.hinted_parallelism);
        self.allowed = goal.min(room);
        // A previous low-CPU group may overlap one busy group. Missing
        // counters, sustained throttling or pressure revoke that prediction immediately.
        self.pair_cap = if reliable && default == self.base && b.cpu_millicores >= 1000 {
            room.min(2 * self.pairing_width())
        } else {
            0
        };
        ensure!(
            active > 0 || self.allowed > 0,
            "not enough memory for a test process"
        );
        Ok(())
    }
}

fn target(
    base: usize,
    max: usize,
    now: usize,
    load: Option<u32>,
    full: bool,
    pressure: bool,
) -> usize {
    if pressure {
        return base;
    }
    match load {
        // At saturation, retire extra lanes as commands finish. Never kill
        // or reschedule a command whose side effects have started.
        None | Some(95..) => base,
        Some(0..=78) if full => (now + (now / 2).max(1)).min(max),
        Some(_) => now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_full_pool_with_measured_slack_lends_slots() {
        assert_eq!(target(2, 6, 2, Some(25), true, false), 3);
        assert_eq!(target(2, 6, 5, Some(25), true, false), 6);
        assert_eq!(target(2, 6, 2, Some(40), false, false), 2);
        assert_eq!(target(2, 6, 4, Some(85), true, false), 4);
        for load in [Some(95), Some(230), None] {
            assert_eq!(target(2, 6, 4, load, true, false), 2);
        }
        assert_eq!(target(2, 6, 5, Some(8), true, true), 2);
    }
}
