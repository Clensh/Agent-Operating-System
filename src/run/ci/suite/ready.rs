//! Overlap known waits with other independent groups. Preserve the
//! longest-first order in each class and globally after a misprediction.
mod stack;
use crate::command::Cost;
use stack::{Head, Stack};

/// Count only time inside the commands. A slow copy or teardown can also
/// make a CPU-bound command look idle. Whole milliseconds round down.
pub(super) fn waiting_after(
    group_us: u128,
    command_ms: u128,
    cost: Cost,
    delay: impl FnOnce() -> Option<u64>,
) -> bool {
    if command_ms < 8 || group_us > command_ms * 1250 {
        return false;
    }
    let minimum_us = match cost.cpu_us {
        // Require a voluntary switch as well as a low CPU charge.
        Some(us) if cost.blocked && us > 0 => 8_000.max(u128::from(us) * 5),
        Some(_) => return false,
        // A sub-tick reading says little about a short command.
        None => match cost.cpu_ms {
            Some(ms) => 100_000.max(u128::from(ms) * 5000),
            None => return false,
        },
    };
    // Only resample a possible wait. Exclude time lost to the quota or a
    // busy neighbour before requiring at most 20% CPU in what remains.
    (command_ms * 1000)
        .checked_sub(minimum_us)
        .is_some_and(|margin| delay().is_some_and(|lost| u128::from(lost) <= margin))
}

/// Within a class, prefer the earliest runnable group. Keep two stacks so
/// even thousands of blocked writers cannot hide a reader or force a rescan.
#[derive(Default)]
struct Queue {
    free: Stack,
    copies: Stack,
}

impl Queue {
    fn len(&self) -> usize {
        self.free.len() + self.copies.len()
    }

    fn eligible(&self, slots: usize) -> usize {
        self.free.len() + slots.min(self.copies.len())
    }

    fn head(&self, slots: usize, room: u64) -> Option<Head> {
        let free = self.free.head(room, false);
        if slots > 0
            && let Some(writer) = self.copies.head(room, true)
            && free.is_none_or(|first| writer.rank < first.rank)
        {
            return Some(writer);
        }
        free
    }

    fn remove(&mut self, head: Head) -> (usize, u64) {
        if head.copy {
            self.copies.remove(head)
        } else {
            self.free.remove(head)
        }
    }
}

/// Keep each reservation with its running group, even when it fails.
pub(super) struct Ticket {
    pub index: usize,
    predicted_wait: bool,
    copy: bool,
    mib: u64,
}

pub(super) struct Ready {
    normal: Queue,
    waits: Queue,
    slots: usize,
    running_waits: usize,
    width: usize,
    pub paired: usize,
    budget: u64,
    pub used_mib: u64,
    pub peak_mib: u64,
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
            budget: u64::MAX,
            used_mib: 0,
            peak_mib: 0,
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

    // Include blocked writers. A free slot can make one runnable as soon
    // as the current command finishes, before the next pressure sample.
    pub fn only_waits(&self, running: usize) -> bool {
        self.width > 0 && running == self.running_waits && self.normal.len() == 0
    }

    pub fn eligible(&self) -> usize {
        self.normal.free.len()
            + self.waits.free.len()
            + self
                .slots
                .min(self.normal.copies.len() + self.waits.copies.len())
    }

    pub fn weigh(&mut self, costs: &[u64], reserved: u64) {
        self.budget = reserved;
        for queue in [&mut self.normal, &mut self.waits] {
            queue.free.weigh(costs);
            queue.copies.weigh(costs);
        }
    }

    #[cfg(test)]
    fn take(&mut self, running: usize) -> Option<Ticket> {
        self.claim(running, u64::MAX, |_| true)
    }

    // Ask for a command permit only after locating a group that fits.
    // A blocked waiter cannot lend its slot to more CPU work.
    pub fn claim(
        &mut self,
        running: usize,
        live_mib: u64,
        admit: impl FnOnce(usize) -> bool,
    ) -> Option<Ticket> {
        let room = self.budget.min(live_mib).saturating_sub(self.used_mib);
        let busy = running - self.running_waits;
        let normal = self.normal.head(self.slots, room);
        let waiting = self.waits.head(self.slots, room);
        let predicted_wait = match (normal, waiting) {
            (None, _) => true,
            (_, None) => false,
            // A retired hint must not give the old wait queue priority.
            (Some(a), Some(b)) if self.width == 0 => b.rank < a.rank,
            _ => busy >= self.width,
        };
        let head = if predicted_wait { waiting? } else { normal? };
        let pairs = self
            .pairs(running)
            .min(self.running_waits + usize::from(predicted_wait));
        if !admit(pairs) {
            return None;
        }
        let (index, mib) = if predicted_wait {
            self.running_waits += 1;
            self.paired += usize::from(running >= self.width && self.width > 0);
            self.waits.remove(head)
        } else {
            self.normal.remove(head)
        };
        self.slots -= usize::from(head.copy);
        self.used_mib += mib;
        self.peak_mib = self.peak_mib.max(self.used_mib);
        Some(Ticket {
            index,
            predicted_wait,
            copy: head.copy,
            mib,
        })
    }

    pub fn finish(&mut self, ticket: Ticket, still_waiting: bool) {
        self.slots += usize::from(ticket.copy);
        self.used_mib -= ticket.mib;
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
