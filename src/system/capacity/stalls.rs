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

#[cfg(test)]
mod tests {
    use super::*;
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
