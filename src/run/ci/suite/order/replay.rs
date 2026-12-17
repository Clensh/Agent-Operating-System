//! Use the same queue and reservation logic as real execution. The only
//! synthetic input is the completion time of each running group.
use super::{Limits, Priority};

impl Limits<'_> {
    pub(super) fn finish_ms(&self, order: &[usize], times: &[u64], width: usize) -> Option<u64> {
        let mut ready = self.queue(order.to_vec(), &[], 0);
        let mut active = Vec::with_capacity(width);
        let mut now = 0;
        let mut end = 0;
        while ready.len() > 0 {
            while active.len() < width {
                let Some(ticket) = ready.claim(active.len(), u64::MAX, |_| true) else {
                    break;
                };
                let until = now + times[ticket.index];
                end = end.max(until);
                active.push((until, ticket));
            }
            now = active.iter().map(|(until, _)| *until).min()?;
            for i in (0..active.len()).rev() {
                if active[i].0 == now {
                    ready.finish(active.swap_remove(i).1, false);
                }
            }
        }
        Some(end)
    }

    pub(super) fn concurrency(&self, i: usize) -> usize {
        let memory = if self.costs.is_empty() {
            self.base
        } else {
            (self.memory / self.costs[i]) as usize
        };
        memory
            .min(if self.writer(i) {
                self.copies
            } else {
                self.base
            })
            .min(self.base)
    }

    pub(super) fn improve(&self, order: &mut Vec<usize>, times: &[u64]) -> Option<Priority> {
        let mut other = order.clone();
        // Reserve a position for groups that cannot run together.
        // Smaller groups can fill the space alongside them.
        other.sort_by_key(|&i| self.concurrency(i));
        if &other == order {
            return None;
        }
        let floor = self.floor(self.base, times.iter().copied()).bound();
        let original = self.finish_ms(order, times, self.base)?;
        // Leave small differences to the stable longest-first order.
        let margin = original.div_ceil(20).max(5);
        if floor + margin > original {
            return None;
        }
        let chosen = self.finish_ms(&other, times, self.base)?;
        if chosen + margin > original {
            return None;
        }
        // A live cap or a loan can change the width. Never deliberately
        // trade a known slowdown at another width for this estimate.
        for width in 2..=self.ceiling {
            if width != self.base
                && self.finish_ms(&other, times, width)? > self.finish_ms(order, times, width)?
            {
                return None;
            }
        }
        *order = other;
        Some(Priority::Constrained {
            original_ms: original,
            chosen_ms: chosen,
        })
    }
}
