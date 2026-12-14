//! The outer step owns the first permit. While another step uses the last
//! extra slot, keep polling completions and the resource sampler too.
use anyhow::Result;
use std::{future::Future, time::Duration};
use tokio::sync::{Semaphore, SemaphorePermit};

pub(super) struct Slots<'a> {
    commands: &'a Semaphore,
    extra: Vec<SemaphorePermit<'a>>,
}

impl<'a> Slots<'a> {
    pub fn new(commands: &'a Semaphore) -> Self {
        Self {
            commands,
            extra: Vec::new(),
        }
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
        let mut slots = Slots::new(&commands);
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
}
