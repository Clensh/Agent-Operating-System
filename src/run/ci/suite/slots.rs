//! The outer step owns the first permit. While another step uses the last
//! extra slot, keep polling completions and the resource sampler too.
use anyhow::Result;
use std::{future::Future, time::Duration};
use tokio::sync::{Semaphore, SemaphorePermit, watch};

pub(super) struct Slots<'a> {
    commands: &'a Semaphore,
    extra: Vec<SemaphorePermit<'a>>,
    sole_step: watch::Receiver<bool>,
}

impl<'a> Slots<'a> {
    pub fn new(commands: &'a Semaphore, sole_step: watch::Receiver<bool>) -> Self {
        Self {
            commands,
            extra: Vec::new(),
            sole_step,
        }
    }

    pub fn solo(&mut self) -> bool {
        *self.sole_step.borrow_and_update()
    }

    pub fn reserve(&mut self, running: usize) -> bool {
        if running > self.extra.len() {
            let Ok(slot) = self.commands.try_acquire() else {
                return false;
            };
            self.extra.push(slot);
        }
        true
    }

    pub fn release(&mut self, running: usize) {
        self.extra.truncate(running.saturating_sub(1));
    }

    /// Return None to revisit admission after a loan or a new pressure sample.
    pub async fn wait<T>(
        &mut self,
        next: impl Future<Output = T>,
        blocked: bool,
        wake: Option<Duration>,
    ) -> Result<Option<T>> {
        if !blocked && wake.is_none() {
            return Ok(Some(next.await));
        }
        tokio::select! {
            item = next => Ok(Some(item)),
            slot = self.commands.acquire(), if blocked => {
                self.extra.push(slot?);
                Ok(None)
            }
            // A busy suite may be below its permit limit. In that case
            // a semaphore alone cannot tell it the last peer just exited.
            changed = self.sole_step.changed(), if wake.is_some() => {
                changed?;
                Ok(None)
            }
            _ = tokio::time::sleep(wake.unwrap_or_default()), if wake.is_some() => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::poll;
    use std::{
        future::{pending, ready},
        pin::pin,
        task::Poll,
    };

    #[tokio::test]
    async fn a_busy_graph_can_wake_a_suite_before_any_of_its_groups_finish() {
        let commands = Semaphore::new(2);
        let _outer = commands.try_acquire().unwrap();
        let other = commands.try_acquire().unwrap();
        let (_tx, rx) = watch::channel(false);
        let mut slots = Slots::new(&commands, rx);
        assert!(slots.reserve(0));
        assert!(!slots.reserve(1));
        {
            let mut waiting = pin!(slots.wait(pending::<()>(), true, None));
            assert!(poll!(&mut waiting).is_pending());
            drop(other);
            assert!(matches!(poll!(&mut waiting), Poll::Ready(Ok(None))));
        }
        assert!(slots.reserve(1));
        assert!(!slots.reserve(2));
        // A cap reduction or completion gives the unused permit back.
        slots.release(1);
        let _another = commands.try_acquire().unwrap();
        assert_eq!(slots.wait(ready(7), true, None).await.unwrap(), Some(7));
    }

    #[tokio::test]
    async fn peer_exit_wakes_a_cpu_limited_suite_without_a_permit_wait() {
        let commands = Semaphore::new(4);
        let (tx, rx) = watch::channel(false);
        let mut slots = Slots::new(&commands, rx);
        assert!(!slots.solo());
        {
            let mut waiting =
                pin!(slots.wait(pending::<()>(), false, Some(Duration::from_secs(60))));
            assert!(poll!(&mut waiting).is_pending());
            tx.send(true).unwrap();
            assert!(matches!(poll!(&mut waiting), Poll::Ready(Ok(None))));
        }
        assert!(slots.solo());
        let mut again = pin!(slots.wait(pending::<()>(), false, Some(Duration::from_secs(60))));
        assert!(poll!(&mut again).is_pending());
    }
}
