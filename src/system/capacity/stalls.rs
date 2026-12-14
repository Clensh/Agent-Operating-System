//! The ten-second average outlives the disk work that produced it. During
//! a test suite compare the kernel's cumulative full-stall counters too.
use std::time::{Duration, Instant};

#[derive(Default, Debug, Clone, Copy)]
pub(in crate::system) struct Counters {
    scopes: u64,
    micros: u128,
    unknown: bool,
}

impl Counters {
    pub fn add(&mut self, level: usize, total: Option<u64>) {
        if let Some(us) = total
            && level < u64::BITS as usize
        {
            self.scopes |= 1 << level;
            // A stall can be counted by the service and its parents. The
            // sum is a conservative upper bound on the worst recent stall.
            self.micros += us as u128;
        } else {
            self.unknown = true;
        }
    }

    fn quiet_since(self, old: Self, elapsed: Duration) -> bool {
        !self.unknown
            && !old.unknown
            && self.scopes != 0
            && self.scopes == old.scopes
            && elapsed >= Duration::from_millis(25)
            && self
                .micros
                .checked_sub(old.micros)
                .is_some_and(|us| us * 100 <= elapsed.as_micros() * 2)
    }
}

#[derive(Default)]
pub(crate) struct IoWindow(Option<(Instant, Counters)>);

impl IoWindow {
    pub(in crate::system) fn quiet(&mut self, counters: Counters) -> bool {
        let now = Instant::now();
        self.0
            .replace((now, counters))
            .is_some_and(|(then, old)| counters.quiet_since(old, now - then))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_recent_quiet_across_the_same_host_and_service_counters() {
        let mut start = Counters::default();
        start.add(0, Some(3000));
        start.add(2, Some(9000));
        let span = Duration::from_millis(100);
        let mut current = start;
        current.micros += 1800;
        assert!(current.quiet_since(start, span));
        assert!(!current.quiet_since(start, Duration::from_millis(10)));
        assert!(!start.quiet_since(current, span));
        current.micros += 300;
        assert!(!current.quiet_since(start, span));
        current = start;
        current.add(1, Some(0));
        assert!(!current.quiet_since(start, span));
        current.add(3, None);
        assert!(!current.quiet_since(current, span));
        assert!(!Counters::default().quiet_since(Counters::default(), span));
    }
}
