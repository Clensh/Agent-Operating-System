//! Bounded launch-order planning for independent test groups. Live
//! admission and result ordering never depend on the predicted finish.
mod constraints;
mod floor;
mod replay;

use super::ready::Ready;
use std::cmp::Reverse;

pub(super) struct Limits<'a> {
    pub base: usize,
    pub ceiling: usize,
    pub memory: u64,
    pub costs: &'a [u64],
    pub copies: usize,
    pub writers: Vec<bool>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Priority {
    Longest,
    Paired,
    Constrained {
        original_ms: u64,
        chosen_ms: u64,
    },
    Waves {
        before: u64,
        after: u64,
    },
    Conflicts {
        original_ms: u64,
        chosen_ms: u64,
        before: u64,
        after: u64,
    },
}

impl Limits<'_> {
    fn writer(&self, i: usize) -> bool {
        !self.writers.is_empty() && self.writers[i]
    }

    fn queue(&self, order: Vec<usize>, waits: &[usize], width: usize) -> Ready {
        let mut ready = Ready::new(order, waits, width, self.copies, |i| self.writer(i));
        if !self.costs.is_empty() {
            ready.weigh(self.costs, self.memory);
        }
        ready
    }

    pub fn plan(
        &self,
        count: usize,
        estimate: impl Fn(usize) -> Option<u64>,
        waits: &[usize],
        width: usize,
    ) -> (Ready, Priority) {
        let mut order: Vec<usize> = (0..count).collect();
        let pairing = Ready::pairing(count, waits, width);
        // Ordinary groups keep the stable order. Bound replay work for
        // generated suites and never displace a live pairing hint.
        let replay = !pairing
            && self.base > 1
            && (3..=2048).contains(&count)
            && count * self.ceiling <= 16384
            && (!self.costs.is_empty() || (self.copies > 0 && self.copies < self.base))
            && order.iter().any(|&i| self.concurrency(i) < self.base);
        let priority = if replay
            && let Some(times) = order
                .iter()
                .map(|&i| estimate(i).filter(|&t| t > 0))
                .collect::<Option<Vec<_>>>()
        {
            order.sort_by_key(|&i| Reverse(times[i]));
            self.improve(&mut order, &times)
                .unwrap_or(Priority::Longest)
        } else if replay
            && !self.costs.is_empty()
            && count <= replay::COLD_GROUPS
            && count * self.ceiling <= 128
            && order.iter().all(|&i| estimate(i).is_none())
        {
            self.first_run(&mut order).unwrap_or(Priority::Longest)
        } else {
            order.sort_by_key(|&i| Reverse(estimate(i).unwrap_or(100)));
            if pairing {
                Priority::Paired
            } else {
                Priority::Longest
            }
        };
        (self.queue(order, waits, width), priority)
    }
}

#[cfg(test)]
mod tests;
