//! Sample only while work is waiting. A slow or blocked test can lend its
//! CPU time without giving up memory, process slots or its position on disk.
mod sample;
use super::spec::{Reservation, Suite};
use crate::system::{Budget, IoWindow};
use anyhow::{Result, ensure};
use sample::Sample;
use std::time::{Duration, Instant};

// The first CPU sample should also be long enough to recheck stale I/O pressure.
const FIRST: Duration = IoWindow::MIN_SAMPLE;
const MIN_MILLICORES: usize = 250;
const QUICK: Duration = Duration::from_millis(40);
const STEADY: Duration = Duration::from_millis(250);

pub(super) struct Launch {
    pub budget: Budget,
    stalls: IoWindow,
    at: Instant,
}

impl Launch {
    fn sample() -> Self {
        let mut stalls = IoWindow::default();
        let budget = Budget::tests(&mut stalls).0;
        Self {
            budget,
            stalls,
            at: Instant::now(),
        }
    }

    // Only scratch directory selection can separate these two decisions.
    // Never carry headroom through a fixture command, a wait or a slow mount.
    pub fn for_scratch(requested: bool, fixture: bool) -> Option<Self> {
        (cfg!(target_os = "linux") && requested && !fixture).then(Self::sample)
    }

    fn current(self, now: Instant) -> Option<Self> {
        (now.saturating_duration_since(self.at) < Duration::from_millis(1)).then_some(self)
    }
}

pub(super) struct Lanes {
    base: usize,
    pub fractional: bool,
    waiting_only: bool,
    requested: usize,
    pub ceiling: usize,
    cost: u64,
    largest_mib: u64,
    pub live_mib: u64,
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
        multiple_waits: bool,
        task: &super::Execution<'_, '_>,
        elastic: bool,
        early: Option<Launch>,
        reservation: &Reservation,
        count: usize,
    ) -> Result<Self> {
        let Launch { budget, stalls, .. } = early
            .and_then(|sample| sample.current(Instant::now()))
            .unwrap_or_else(Launch::sample);
        let cost = reservation.group;
        let reserved = task.memory_mib - reservation.shared;
        let cap = suite
            .max_parallelism
            .unwrap_or(64)
            .min(count)
            .min((reserved / cost) as usize);
        // Keep the reservation separate from the transient admission cap.
        // A slow sample during discovery must not freeze the suite at one.
        let base = task.threads.min(cap);
        let fractional = budget.cpu_millicores < 1000;
        // A fraction of a CPU cannot sustain even one busy command. Allow
        // overlap there only after a successful run identified two waits.
        let may_lend = elastic
            && suite.adaptive.unwrap_or(true)
            && budget.cpu_millicores >= MIN_MILLICORES
            && (!fractional || multiple_waits);
        let ceiling = if may_lend { cap.min(base * 4) } else { base };
        let sample = (ceiling > base)
            .then(crate::system::CpuSample::start)
            .flatten();
        let mut this = Self {
            base,
            fractional,
            waiting_only: false,
            requested: base,
            ceiling,
            cost,
            largest_mib: reservation.costs.iter().max().copied().unwrap_or(0),
            live_mib: u64::MAX,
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
        this.cap(budget, 0, 0, true)?;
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
        active_mib: u64,
        running_before_wake: usize,
        solo: bool,
        mixed_remaining: Option<usize>,
        waiting_only: bool,
    ) -> Result<()> {
        if self.fractional && waiting_only != self.waiting_only {
            self.waiting_only = waiting_only;
            if waiting_only && self.sample.is_some() {
                // Start serially and measure the waiting phase by itself.
                self.restart_sample();
            } else {
                // A stale hint must revoke loans before the next launch.
                self.requested = self.base;
                self.allowed = self.allowed.min(self.base);
            }
        }
        if solo != self.solo && self.sample.is_some() {
            self.solo = solo;
            if running_before_wake > 0 {
                // A step can now enter or leave while we're running. Avoid
                // mixing two different CPU allowances in the same sample.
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
        // An idle pool can have space for a small group but only large
        // groups left. Recheck live memory after the previous group exits.
        let retry =
            self.allowed == 0 || (running_before_wake > 0 && self.live_mib < self.largest_mib);
        if self.previous.elapsed() >= self.interval || (active == 0 && retry) {
            let (budget, recovered) = Budget::tests(&mut self.stalls);
            // While another step owns CPU, measure against our reservation.
            // Once it finishes, a busy group using one of two available
            // cores is only at half capacity. Expansion still needs measured
            // slack, a command permit and memory for every additional group.
            let capacity = if solo {
                self.ceiling.min(budget.group_parallelism()).max(self.base)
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
            self.requested = if !self.fractional {
                sample.target(floor, self.ceiling, previous)
            } else if self.waiting_only {
                sample.fractional_target(self.ceiling, previous)
            } else {
                self.base
            };
            self.interval = if self.requested > previous {
                self.increases += 1;
                QUICK
            } else if self.waiting_only
                && self.requested < self.ceiling
                && !pressure
                && !load.contended
            {
                QUICK
            } else if self.requested == self.base && !pressure && !load.contended {
                STEADY
            } else {
                Duration::from_millis(100)
            };
            let old = self.allowed;
            self.cap(budget, active, active_mib, load.can_pair)?;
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

    fn cap(&mut self, b: Budget, active: usize, active_mib: u64, reliable: bool) -> Result<()> {
        // Live headroom excludes work already in progress. Keep both
        // the command count cap and a byte budget until the next sample.
        self.live_mib = active_mib.saturating_add(b.command_memory_mib.unwrap_or(u64::MAX));
        let free = b
            .command_memory_mib
            .map_or(self.ceiling, |m| (m / self.cost) as usize);
        let default = self.base.min(b.group_parallelism());
        let insufficient =
            b.cpu_millicores < 1000 && !(self.waiting_only && b.cpu_millicores >= MIN_MILLICORES);
        let goal = if default < self.base || insufficient {
            default
        } else {
            self.requested
        };
        let room = self.ceiling.min(active + free).min(b.hinted_parallelism);
        self.allowed = goal.min(room);
        // A previous low-CPU group may overlap one busy group. Missing
        // counters, sustained throttling or pressure revoke that prediction immediately.
        self.pair_cap =
            if !self.fractional && reliable && default == self.base && b.cpu_millicores >= 1000 {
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

#[test]
fn the_launch_sample_expires_and_cannot_span_a_fixture() {
    assert!(Launch::for_scratch(true, true).is_none());
    assert!(Launch::for_scratch(false, false).is_none());
    let mut launch = Launch::sample();
    launch.budget.command_memory_mib = Some(0);
    let at = launch.at;
    let recent = launch.current(at + Duration::from_micros(300)).unwrap();
    assert_eq!(recent.budget.command_memory_mib, Some(0));
    assert!(recent.current(at + Duration::from_millis(1)).is_none());
}
