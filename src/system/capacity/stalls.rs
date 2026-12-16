//! A ten-second average can outlive a disk stall. Compare the recent
//! full-stall fraction at the host and each enclosing cgroup separately.
use std::time::{Duration, Instant};

#[derive(Default, Debug, Clone, Copy)]
pub(in crate::system) struct Counters {
    scopes: u16,
    micros: [u64; 16],
    unknown: bool,
}

impl Counters {
    pub fn add(&mut self, level: usize, total: Option<u64>) {
        if let Some(us) = total
            && let Some(counter) = self.micros.get_mut(level)
        {
            self.scopes |= 1 << level;
            *counter = us;
        } else {
            self.unknown = true;
        }
    }

    fn max_lanes(self, old: Self, elapsed: Duration) -> Option<usize> {
        if self.unknown
            || old.unknown
            || self.scopes == 0
            || self.scopes != old.scopes
            || elapsed < IoWindow::MIN_SAMPLE
        {
            return None;
        }
        // The same disk wait can appear in the child, slice and host. Use
        // the worst fraction. A reset in any one scope invalidates the sample.
        let mut worst = 0;
        for (now, before) in self.micros.iter().zip(old.micros) {
            worst = worst.max(now.checked_sub(before)?);
        }
        let scaled = u128::from(worst) * 100;
        let us = elapsed.as_micros();
        if scaled <= us * 2 {
            Some(64)
        } else if scaled <= us * 20 {
            // One disk waiter can block a serial queue. Allow a second
            // independent group but forbid a wider fan-out in this band.
            Some(2)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct IoWindow(Option<(Instant, Counters)>);

impl IoWindow {
    pub(crate) const MIN_SAMPLE: Duration = Duration::from_millis(25);

    pub(in crate::system) fn max_lanes(&mut self, counters: Counters) -> Option<usize> {
        let now = Instant::now();
        self.0
            .replace((now, counters))
            .and_then(|(then, old)| counters.max_lanes(old, now - then))
    }
}

// A worker pool fixes its width until the command exits. Require a longer
// sample than a live suite, no new full IO stalls anywhere and no increase
// in the rolling average. Never sample by delaying a launch.
#[derive(Default)]
pub(crate) struct QuietIo(Option<(Instant, Counters, f64)>);

impl QuietIo {
    pub(in crate::system) fn observe(&mut self, limits: &super::Limits, now: Instant) -> bool {
        let c = limits.io_stalls;
        let io = limits.io_pressure;
        // Require the host, the process cgroup and no holes between scopes.
        let complete = !c.unknown && c.scopes >= 3 && c.scopes & c.scopes.wrapping_add(1) == 0;
        if !complete || !(io > 5. && io <= 10. && limits.memory_pressure <= 2.) {
            self.0 = None;
            return false;
        }
        self.0
            .replace((now, c, io))
            .is_some_and(|(then, prev, avg)| {
                now.saturating_duration_since(then) >= Duration::from_millis(100)
                    && io <= avg
                    && c.scopes == prev.scopes
                    && c.micros == prev.micros
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_flat_counter_window_can_fix_the_launch_width() {
        use super::super::Limits;
        let mut sample = Limits {
            io_pressure: 8.,
            ..Limits::default()
        };
        sample.io_stalls.add(0, Some(12345));
        sample.io_stalls.add(1, Some(99));
        let now = Instant::now();
        let allows = |other: Limits, ms| {
            let mut probe = QuietIo::default();
            assert!(!probe.observe(&sample, now));
            probe.observe(&other, now + Duration::from_millis(ms))
        };
        assert!(!allows(sample, 99));
        assert!(allows(sample, 100));
        assert!(allows(
            Limits {
                io_pressure: 5.01,
                ..sample
            },
            500
        ));
        assert!(!allows(
            Limits {
                io_pressure: 8.01,
                ..sample
            },
            200
        ));
        assert!(!allows(
            Limits {
                memory_pressure: 2.01,
                ..sample
            },
            200
        ));
        for (level, value) in [
            (0, Some(12346)),
            (0, Some(12344)),
            (1, Some(100)),
            (2, Some(0)),
            (2, None),
            (3, Some(10)),
        ] {
            let mut changed = sample;
            changed.io_stalls.add(level, value);
            assert!(!allows(changed, 500));
        }
        for level in [0, 2, 16] {
            let mut incomplete = Limits {
                io_pressure: 9.,
                ..Limits::default()
            };
            incomplete.io_stalls.add(0, Some(11));
            incomplete.io_stalls.add(level, Some(22));
            let mut probe = QuietIo::default();
            assert!(!probe.observe(&incomplete, now));
            assert!(!probe.observe(&incomplete, now + Duration::from_secs(2)));
        }
    }

    #[test]
    fn only_a_consistent_recent_sample_can_relax_the_disk_cap() {
        let mut start = Counters::default();
        start.add(0, Some(3000));
        start.add(2, Some(9000));
        let span = Duration::from_millis(100);
        let mut current = start;
        current.add(0, Some(4_800));
        current.add(2, Some(10_800));
        assert_eq!(current.max_lanes(start, span), Some(64));
        assert_eq!(current.max_lanes(start, Duration::from_millis(10)), None);
        current.add(0, Some(23_000));
        assert_eq!(current.max_lanes(start, span), Some(2));
        current.add(0, Some(23_001));
        assert_eq!(current.max_lanes(start, span), None);
        current.add(0, Some(2_999)); // reset despite a higher total
        assert_eq!(current.max_lanes(start, span), None);
        current = start;
        current.add(1, Some(0));
        assert_eq!(current.max_lanes(start, span), None);
        current.add(3, None);
        assert_eq!(current.max_lanes(current, span), None);
        let mut deep = start;
        deep.add(16, Some(0));
        assert_eq!(deep.max_lanes(deep, span), None);
        assert_eq!(
            Counters::default().max_lanes(Counters::default(), span),
            None
        );
    }
}
