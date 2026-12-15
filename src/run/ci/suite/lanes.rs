//! Sample only while work is waiting. A slow or blocked test can lend its
//! CPU time without giving up memory, process slots or its position on disk.
use super::spec::Suite;
use crate::{
    run::admission::EXTRA_MIB,
    system::{Budget, IoWindow},
};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

// The first CPU sample should also be long enough to recheck stale I/O pressure.
const FIRST: Duration = IoWindow::MIN_SAMPLE;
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
        let ceiling = if may_lend { cap.min(base * 4) } else { base };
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
            interval: if sample.is_some() { FIRST } else { STEADY },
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

    fn restart_sample(&mut self) {
        self.sample = crate::system::CpuSample::start();
        self.previous = Instant::now();
        self.interval = FIRST;
    }

    pub fn refresh(
        &mut self,
        active: usize,
        running_before_wake: usize,
        solo: bool,
        mixed_remaining: Option<usize>,
    ) -> Result<()> {
        if solo && !self.solo && self.sample.is_some() {
            self.solo = true;
            if running_before_wake > 0 {
                // Including the departed command's CPU time could hide
                // the spare capacity for another 250 ms.
                self.restart_sample();
            }
        }
        // Recheck before refilling borrowed slots. Several waits can end
        // together and hand a wide pool to the next CPU-bound phase.
        if active < running_before_wake
            && (self.allowed > self.base || running_before_wake > self.base)
        {
            self.interval = FIRST;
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
            let sample = Sample {
                cpu: load.percent.filter(|_| !pressure),
                full: running_before_wake >= self.allowed && self.allowed >= previous,
                contended: load.contended,
                mixed_tail: mixed_remaining == Some(previous + 1),
                measured: running_before_wake.min(self.pair_cap),
            };
            self.requested = sample.target(floor, self.ceiling, previous);
            self.interval = if self.requested > previous {
                self.increases += 1;
                QUICK
            } else if self.requested == self.base && !pressure && !load.contended {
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
        // A new group can wait on I/O even if its predecessor saturated
        // the only CPU. Do this after any due capacity check. Short groups
        // share one sample window instead of restarting it on each exit.
        if active == 0
            && running_before_wake == 1
            && self.allowed == 1
            && self.interval > QUICK
            && self.sample.is_some()
        {
            self.restart_sample();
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

#[derive(Default, Clone, Copy)]
struct Sample {
    cpu: Option<u32>,
    full: bool,
    contended: bool,
    mixed_tail: bool,
    measured: usize,
}

impl Sample {
    fn target(self, base: usize, max: usize, now: usize) -> usize {
        // Retire extra slots by leaving them empty. Running tests always finish.
        let Some(cpu @ 0..=94) = self.cpu else {
            return base;
        };
        let spare = self.full && cpu <= 78;
        if self.contended {
            // Runnable stalls can look like spare CPU. Preserve at most one
            // overlapping wait per slot. In a measured mixture of CPU work
            // and waits, allow one final group to overlap the last batch.
            let extra = usize::from(spare && self.mixed_tail);
            return (now + extra).min(2 * base + extra).min(max);
        }
        if !spare {
            return now;
        }
        // Start from the width whose CPU cost we just measured. Predicted
        // waits can already occupy slots beyond the ordinary request.
        let now = now.max(self.measured);
        if cpu <= 20 {
            return (now * 2).min(max);
        }
        (now + (now / 2).max(1)).min(max).min((3 * base).max(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_live_pair_can_expand_only_on_a_full_uncontended_sample() {
        let mut sample = Sample {
            cpu: Some(44),
            full: true,
            measured: 2,
            ..Sample::default()
        };
        assert_eq!(sample.target(1, 4, 1), 3);
        sample.cpu = Some(12);
        assert_eq!(sample.target(1, 4, 1), 4);
        assert_eq!(sample.target(1, 2, 1), 2);
        sample.contended = true;
        assert_eq!(sample.target(1, 4, 1), 1);
        sample.contended = false;
        sample.full = false;
        assert_eq!(sample.target(1, 4, 1), 1);
        sample.full = true;
        sample.cpu = Some(91);
        assert_eq!(sample.target(1, 4, 1), 1);
    }

    #[test]
    fn only_a_full_pool_with_measured_slack_lends_slots() {
        let full = |percent| Sample {
            cpu: Some(percent),
            full: true,
            ..Sample::default()
        };
        let busy = Sample {
            contended: true,
            ..full(50)
        };
        let mixed = Sample {
            mixed_tail: true,
            ..busy
        };
        assert_eq!(full(20).target(1, 4, 2), 4);
        assert_eq!(full(21).target(1, 4, 2), 3);
        assert_eq!(full(40).target(1, 4, 3), 3);
        assert_eq!(full(25).target(2, 6, 2), 3);
        assert_eq!(full(25).target(2, 6, 5), 6);
        assert_eq!(full(85).target(2, 6, 4), 4);
        assert_eq!(busy.target(1, 4, 1), 1);
        assert_eq!(busy.target(1, 4, 4), 2);
        assert_eq!(mixed.target(1, 4, 2), 3);
        assert_eq!(mixed.target(1, 2, 2), 2);
        assert_eq!(mixed.target(4, 16, 8), 9);
        for sample in [full(10), mixed] {
            let partial = Sample {
                full: false,
                ..sample
            };
            assert_eq!(partial.target(2, 6, 2), 2);
            for cpu in [Some(95), Some(230), None] {
                assert_eq!(Sample { cpu, ..sample }.target(2, 6, 4), 2);
            }
        }
    }
}
