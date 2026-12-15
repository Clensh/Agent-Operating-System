//! Overlap known waits with other independent groups. Preserve the
//! longest-first order in each class and globally after a misprediction.
use super::lanes::Lanes;
use crate::command::Cost;

/// Count only time inside the commands. A slow copy or teardown can also
/// make a CPU-bound command look idle. Whole milliseconds round down.
pub(super) fn waiting(group_us: u128, command_ms: u128, cost: Cost) -> bool {
    if command_ms < 8 || group_us > command_ms * 1250 {
        return false;
    }
    if let Some(us) = cost.cpu_us {
        // Require a voluntary switch as well as a low CPU charge. A
        // process preempted by a busy neighbour can appear to be a waiter.
        return cost.blocked && us > 0 && u128::from(us) <= command_ms * 200;
    }
    // A sub-tick reading says little about a short command.
    command_ms >= 100
        && cost
            .cpu_ms
            .is_some_and(|used| u128::from(used) <= command_ms / 5)
}

/// Within a class, prefer the earliest runnable group. Keep two stacks so
/// even thousands of blocked writers cannot hide a reader or force a rescan.
#[derive(Default)]
struct Queue {
    free: Vec<(usize, usize)>,
    copies: Vec<(usize, usize)>,
}

impl Queue {
    fn len(&self) -> usize {
        self.free.len() + self.copies.len()
    }

    fn eligible(&self, slots: usize) -> usize {
        self.free.len() + slots.min(self.copies.len())
    }

    fn head(&self, slots: usize) -> Option<(usize, bool)> {
        let free = self.free.last();
        if let Some(&(rank, _)) = self.copies.last()
            && slots > 0
            && free.is_none_or(|f| rank < f.0)
        {
            return Some((rank, true));
        }
        free.map(|&(rank, _)| (rank, false))
    }

    fn pop(&mut self, copy: bool) -> Option<usize> {
        let next = if copy {
            self.copies.pop()
        } else {
            self.free.pop()
        };
        Some(next?.1)
    }
}

/// Keep each reservation with its running group, even when it fails.
pub(super) struct Ticket {
    pub index: usize,
    predicted_wait: bool,
    copy: bool,
}

pub(super) struct Ready {
    normal: Queue,
    waits: Queue,
    slots: usize,
    running_waits: usize,
    width: usize,
    pub paired: usize,
}

impl Ready {
    pub fn new(
        order: Vec<usize>,
        waits: &[usize],
        width: usize,
        slots: usize,
        needs_copy: impl Fn(usize) -> bool,
    ) -> Self {
        let pair = width > 0 && !waits.is_empty() && order.len() > width;
        let mut normal = Queue::default();
        let mut waiting = Queue::default();
        for (rank, i) in order.into_iter().enumerate().rev() {
            let queue = if pair && waits.binary_search(&i).is_ok() {
                &mut waiting
            } else {
                &mut normal
            };
            let stack = if needs_copy(i) {
                &mut queue.copies
            } else {
                &mut queue.free
            };
            stack.push((rank, i));
        }
        Self {
            normal,
            waits: waiting,
            slots,
            width,
            running_waits: 0,
            paired: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.normal.len() + self.waits.len()
    }

    fn pairs(&self, running: usize) -> usize {
        let waiting = self.waits.eligible(self.slots) + self.running_waits;
        // Two known waits may also overlap. Count each available file
        // slot just once, even when both queues have pending writers.
        let extra = (running + self.eligible()).saturating_sub(self.width);
        self.width.min(waiting).min(extra)
    }

    pub fn eligible(&self) -> usize {
        self.normal.free.len()
            + self.waits.free.len()
            + self
                .slots
                .min(self.normal.copies.len() + self.waits.copies.len())
    }

    pub fn limit(&self, running: usize, lanes: &Lanes) -> usize {
        lanes
            .allowed(self.pairs(running))
            .min(running + self.eligible())
    }

    // Fill the CPU reservation first. A prediction can never be spent
    // launching an extra CPU-heavy group when its partner has finished.
    pub fn take(&mut self, running: usize) -> Option<Ticket> {
        let busy = running - self.running_waits;
        let normal = self.normal.head(self.slots);
        let waiting = self.waits.head(self.slots);
        let predicted_wait = match (normal, waiting) {
            (None, _) => true,
            (_, None) => false,
            // A retired hint must not give the old wait queue priority.
            (Some((a, _)), Some((b, _))) if self.width == 0 => b < a,
            _ => busy >= self.width,
        };
        let (queue, (_, copy)) = if predicted_wait {
            (&mut self.waits, waiting?)
        } else {
            (&mut self.normal, normal?)
        };
        let index = queue.pop(copy)?;
        if predicted_wait {
            self.running_waits += 1;
            self.paired += usize::from(running >= self.width && self.width > 0);
        }
        self.slots -= usize::from(copy);
        Some(Ticket {
            index,
            predicted_wait,
            copy,
        })
    }

    pub fn finish(&mut self, ticket: Ticket, still_waiting: bool) {
        self.slots += usize::from(ticket.copy);
        if ticket.predicted_wait {
            self.running_waits -= 1;
            // A test's behavior can change without changing its command.
            // Retire the hint for the rest of the run without interrupting it.
            if !still_waiting {
                self.width = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests;
