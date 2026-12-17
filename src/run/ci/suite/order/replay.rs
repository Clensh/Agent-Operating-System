//! Use the same queue and reservation logic as real execution. The only
//! synthetic input is the completion time of each running group.
use super::{Limits, Priority};

pub(super) const COLD_GROUPS: usize = 16;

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

    // A pressure cap or an idle peer can change the number of slots in
    // mid-run. Screen every other possible fixed width before a switch.
    fn safe_widths(&self, order: &[usize], other: &[usize], times: &[u64]) -> bool {
        (2..=self.ceiling).all(|width| {
            if width == self.base {
                return true;
            }
            matches!(
                (self.finish_ms(other,times,width), self.finish_ms(order,times,width)),
                (Some(new),Some(old)) if new<=old
            )
        })
    }

    fn waves(&self, order: &[usize], proposal: &[usize]) -> Option<(u64, u64)> {
        let equal = &[1; super::constraints::MAX_CONFLICT_GROUPS][..order.len()];
        let before = self.finish_ms(order, equal, self.base)?;
        let after = self.finish_ms(proposal, equal, self.base)?;
        (after < before && self.safe_widths(order, proposal, equal)).then_some((before, after))
    }

    pub(super) fn first_run(&self, order: &mut Vec<usize>) -> Option<Priority> {
        let proposal = self.conflict_order(order)?;
        let (before, after) = self.waves(order, &proposal)?;
        if 5 * after > 4 * before {
            return None;
        }
        // No history. Reject a suggested order if making any one group
        // instantaneous, twice as fast, or up to four times as slow could
        // turn the equal-duration win into a loss at the base width.
        let times = &mut [2; COLD_GROUPS][..order.len()];
        for i in 0..order.len() {
            for span in [8, 0, 4, 1] {
                times[i] = span;
                if self.finish_ms(&proposal, times, self.base)?
                    > self.finish_ms(order, times, self.base)?
                {
                    return None;
                }
            }
            times[i] = 2;
        }
        *order = proposal;
        Some(Priority::Waves { before, after })
    }

    pub(super) fn improve(&self, order: &mut Vec<usize>, times: &[u64]) -> Option<Priority> {
        let mut other = order.clone();
        other.sort_by_key(|&i| self.concurrency(i));
        let conflicts = self.conflict_order(order).filter(|ids| *ids != other);
        if other == *order && conflicts.is_none() {
            return None;
        }

        let original_ms = self.finish_ms(order, times, self.base)?;
        let margin = original_ms.div_ceil(20).max(5);
        let floor = self.floor(self.base, times).bound();
        if floor + margin > original_ms {
            return None;
        }
        let mut best = original_ms;
        let mut priority = None;
        if other != *order
            && let Some(chosen_ms) = self.finish_ms(&other, times, self.base)
            && chosen_ms + margin <= best
            && self.safe_widths(order, &other, times)
        {
            best = chosen_ms;
            *order = other;
            priority = Some(Priority::Constrained {
                original_ms,
                chosen_ms,
            });
        }
        // Some groups have a single possible partner, even when several
        // groups have the same individual concurrency. Require a second
        // win with identical durations to avoid relying on precise timings.
        if floor + margin <= best
            && let Some(proposal) = conflicts
            && let Some(chosen_ms) = self.finish_ms(&proposal, times, self.base)
            && chosen_ms + margin <= best
            && self.safe_widths(order, &proposal, times)
            && let Some((before, after)) = self.waves(order, &proposal)
        {
            *order = proposal;
            return Some(Priority::Conflicts {
                original_ms,
                chosen_ms,
                before,
                after,
            });
        }
        priority
    }
}
