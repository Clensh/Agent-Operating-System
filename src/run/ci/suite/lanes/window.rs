//! Keep the regular pressure deadline while testing for a change of workload.
use super::{FIRST, QUICK, STEADY};
use crate::system::{CpuLoad, CpuSample};
use std::time::{Duration, Instant};

pub(super) struct Window {
    meter: Option<CpuSample>,
    replacement: Option<CpuSample>,
    since: Instant,
    interval: Duration,
}

impl Window {
    pub fn new(elastic: bool) -> Self {
        let meter = elastic.then(CpuSample::start).flatten();
        Self {
            interval: if meter.is_some() { FIRST } else { STEADY },
            since: Instant::now(),
            meter,
            replacement: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.meter.is_some()
    }

    pub fn restart(&mut self) {
        self.replacement = None;
        self.meter = CpuSample::start();
        self.since = Instant::now();
        self.interval = FIRST;
    }

    pub fn expedite(&mut self) {
        self.interval = FIRST;
    }

    // Only a full pool changing composition can expose useful new capacity.
    // Back-to-back exits share a window. A serial handoff starts from idle.
    pub fn after_exit(&mut self, running: usize, active: usize, allowed: usize, base: usize) {
        if !self.enabled() || !recheck_after_exit(running, active, allowed, self.interval) {
            return;
        }
        if allowed == 1 {
            self.restart();
        } else if allowed == base && self.replacement.is_none() && self.remaining() > FIRST {
            self.replacement = CpuSample::start();
        }
    }

    fn remaining(&self) -> Duration {
        self.interval.saturating_sub(self.since.elapsed())
    }

    pub fn delay(&self) -> Duration {
        let regular = self.remaining();
        self.replacement
            .as_ref()
            .map_or(regular, |s| regular.min(FIRST.saturating_sub(s.elapsed())))
    }

    // A replacement running flat out needs no extra scan of memory, task
    // and pressure counters. The scheduled scan keeps its original deadline.
    pub fn due(&mut self, force: bool, base: usize) -> bool {
        if force || self.remaining().is_zero() {
            self.replacement = None;
            return true;
        }
        let Some(window) = self.replacement.take_if(|s| s.elapsed() >= FIRST) else {
            return false;
        };
        if window.saturated(base) {
            return false;
        }
        self.meter = Some(window);
        true
    }

    pub fn read(&mut self, millicores: usize) -> CpuLoad {
        let load = self.meter.as_mut().and_then(|meter| meter.read(millicores));
        self.since = Instant::now();
        load.unwrap_or_default()
    }

    pub fn schedule(&mut self, interval: Duration) {
        self.interval = interval;
    }
}

fn recheck_after_exit(running: usize, active: usize, allowed: usize, interval: Duration) -> bool {
    running == allowed
        && active < running
        && (interval == STEADY || (allowed == 1 && interval > QUICK))
}

#[test]
fn replacing_a_busy_group_can_reveal_spare_cpu_before_the_steady_poll() {
    // At two CPUs the first two groups may both be busy until the handoff.
    // The following two can be waiting on pipes while more work is queued.
    assert!(recheck_after_exit(2, 1, 2, STEADY));
    assert!(recheck_after_exit(8, 7, 8, STEADY));
    assert!(recheck_after_exit(1, 0, 1, STEADY));
    assert!(recheck_after_exit(1, 0, 1, Duration::from_millis(100)));
    // A flurry of short jobs must not keep pushing the next sample out.
    for interval in [FIRST, QUICK] {
        assert!(!recheck_after_exit(2, 1, 2, interval));
    }
    // Do not accelerate a wide pool that is still checking for contention.
    assert!(!recheck_after_exit(2, 1, 2, Duration::from_millis(100)));
    assert!(!recheck_after_exit(2, 2, 2, STEADY));
    assert!(!recheck_after_exit(2, 1, 4, STEADY));
    assert!(!recheck_after_exit(3, 2, 2, STEADY));
}

#[test]
fn the_early_reading_can_only_bring_the_regular_check_forward() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cpu.stat");
    let probe = |cost: u64| {
        std::fs::write(&path, "usage_usec 0\n").unwrap();
        let meter = CpuSample::fixture(path.clone(), Instant::now() - FIRST);
        std::fs::write(&path, format!("usage_usec {cost}\n")).unwrap();
        Some(meter)
    };
    let mut time = Window::new(false);
    time.schedule(Duration::from_secs(3600));
    let regular = time.since;
    time.replacement = probe(1_000_000_000);
    assert_eq!(time.delay(), Duration::ZERO);
    assert!(!time.due(false, 2));
    assert_eq!(time.since, regular);
    assert!(time.replacement.is_none());
    assert!(!time.enabled());

    time.replacement = probe(0);
    assert!(time.due(false, 2));
    assert!(time.enabled());
    assert!(time.replacement.is_none());

    time.replacement = probe(1_000_000_000);
    time.schedule(Duration::ZERO);
    assert!(time.due(false, 2));
    assert!(time.replacement.is_none());
}
