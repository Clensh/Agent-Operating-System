//! Brief gaps between commands can outlive a pressure reading. Charge
//! overlapping sleeps only once, across all steps and suites in a graph.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const ALLOWANCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Holds {
    completed: Cell<Duration>,
    active: Cell<Option<(Instant, usize)>>,
}

struct Sleep<'a>(&'a Holds);

impl Drop for Sleep<'_> {
    fn drop(&mut self) {
        let (start, count) = self.0.active.get().expect("registered capacity wait");
        if count == 1 {
            self.0.completed.set(self.0.elapsed());
            self.0.active.set(None);
        } else {
            self.0.active.set(Some((start, count - 1)));
        }
    }
}

impl Holds {
    pub fn elapsed(&self) -> Duration {
        self.completed.get()
            + self
                .active
                .get()
                .map_or(Duration::ZERO, |(t, _)| t.elapsed())
    }

    fn sleep(&self) -> Sleep<'_> {
        let (start, count) = self.active.get().unwrap_or_else(|| (Instant::now(), 0));
        self.active.set(Some((start, count + 1)));
        Sleep(self)
    }

    pub fn recovery(&self) -> Recovery<'_> {
        Recovery {
            holds: self,
            next: Duration::ZERO,
        }
    }
}

pub(super) struct Recovery<'a> {
    holds: &'a Holds,
    next: Duration,
}

impl Recovery<'_> {
    pub fn available(&self) -> bool {
        self.holds.elapsed() < ALLOWANCE
    }

    pub fn resample(&self) -> bool {
        !self.next.is_zero()
    }

    pub fn resumed(&mut self) {
        self.next = Duration::ZERO;
    }

    pub async fn pause(&mut self, deadline: Instant) {
        // First re-read immediately. A short command can finish within
        // the normal sample period.
        if self.next.is_zero() {
            self.next = Duration::from_millis(10);
            return;
        }
        let delay = self
            .next
            .min(ALLOWANCE.saturating_sub(self.holds.elapsed()))
            .min(deadline.saturating_duration_since(Instant::now()));
        if !delay.is_zero() {
            let _guard = self.holds.sleep();
            tokio::time::sleep(delay).await;
        }
        self.next = (self.next * 2).min(Duration::from_millis(125));
    }
}

#[test]
fn simultaneous_holds_charge_one_interval_and_resuming_keeps_the_graph_limit() {
    let holds = Holds::default();
    let first = holds.sleep();
    let second = holds.sleep();
    drop(first);
    assert_eq!(holds.completed.get(), Duration::ZERO);
    let elapsed = holds.elapsed();
    drop(second);
    assert!(holds.completed.get() >= elapsed);
    assert!(holds.active.get().is_none());

    holds.completed.set(ALLOWANCE);
    let mut backoff = holds.recovery();
    backoff.resumed();
    assert!(!backoff.available());
}
