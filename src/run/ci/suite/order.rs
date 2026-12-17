//! Evaluate alternate launch orders only for independent groups with
//! complete timing estimates. Real admission and result ordering never
//! depend on the predicted finish times.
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
    Constrained { original_ms: u64, chosen_ms: u64 },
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
        // Keep ordinary groups on the original path. Bound replay work
        // for generated suites and never displace a live pairing hint.
        let mut priority = if pairing {
            Priority::Paired
        } else {
            Priority::Longest
        };
        if !pairing
            && self.base > 1
            && (3..=2048).contains(&count)
            && count * self.ceiling <= 16384
            && (!self.costs.is_empty() || (self.copies > 0 && self.copies < self.base))
            && order.iter().any(|&i| self.concurrency(i) < self.base)
            && let Some(times) = order
                .iter()
                .map(|&i| estimate(i).filter(|&t| t > 0))
                .collect::<Option<Vec<_>>>()
        {
            order.sort_by_key(|&i| Reverse(times[i]));
            if let Some(selected) = self.improve(&mut order, &times) {
                priority = selected;
            }
        } else {
            order.sort_by_key(|&i| Reverse(estimate(i).unwrap_or(100)));
        }
        (self.queue(order, waits, width), priority)
    }
}

#[cfg(test)]
mod tests;
