//! Interleave groups which spent most of a successful run waiting with
//! groups that need a CPU. Keep longest-first order inside each class.
use super::lanes::Lanes;

/// Allow for coarse Linux accounting. An absent measurement says nothing
/// about a group's CPU cost. Treat short commands conservatively too.
pub(super) fn waiting(ms: u64, cpu: Option<u64>) -> bool {
    ms >= 100 && cpu.is_some_and(|used| used <= ms / 5)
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

    fn pop(&mut self, slots: usize) -> Option<(usize, bool)> {
        let copy = slots > 0
            && self
                .copies
                .last()
                .is_some_and(|c| self.free.last().is_none_or(|f| c.0 < f.0));
        let next = if copy {
            self.copies.pop()
        } else {
            self.free.pop()
        };
        Some((next?.1, copy))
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
        let pair = width > 0 && !waits.is_empty() && waits.len() < order.len();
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
        let normal = self.normal.eligible(self.slots) + (running - self.running_waits);
        self.width.min(waiting).min(normal)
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
        let predicted_wait = self.normal.eligible(self.slots) == 0
            || (self.waits.eligible(self.slots) > 0 && busy >= self.width);
        let queue = if predicted_wait {
            &mut self.waits
        } else {
            &mut self.normal
        };
        let (index, copy) = queue.pop(self.slots)?;
        if predicted_wait {
            self.running_waits += 1;
            self.paired += usize::from(busy > 0 && self.width > 0);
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
mod tests {
    use super::*;

    #[test]
    fn one_copy_slot_can_move_between_classes_without_blocking_readers() {
        // Index 0, 1 and 2 need a private file. Only 0 and 4 predict a wait.
        let mut ready = Ready::new(vec![1, 0, 2, 4, 3], &[0, 4], 1, 1, |i| i < 3);
        let writer = ready.take(0).unwrap();
        assert!(writer.index == 1 && writer.copy && !writer.predicted_wait);
        assert_eq!(ready.eligible(), 2);
        let reader = ready.take(1).unwrap();
        assert!(reader.index == 4 && !reader.copy && reader.predicted_wait);
        let other = ready.take(2).unwrap();
        assert!(other.index == 3 && !other.copy && !other.predicted_wait);
        assert_eq!(ready.eligible(), 0);
        assert!(ready.take(3).is_none());
        ready.finish(reader, true);
        assert_eq!(ready.pairs(2), 0);
        assert_eq!(ready.eligible(), 0);
        ready.finish(writer, false);
        assert_eq!(ready.eligible(), 1);
        let slow = ready.take(1).unwrap();
        assert!(slow.index == 0 && slow.copy && slow.predicted_wait);
        assert_eq!(ready.eligible(), 0);
        ready.finish(slow, false);
        let last = ready.take(1).unwrap();
        assert!(last.index == 2 && last.copy);
        ready.finish(other, false);
        ready.finish(last, false);
        assert_eq!(ready.slots, 1);
        assert_eq!(ready.len(), 0);
    }

    #[test]
    fn lend_only_to_distinct_complementary_groups_and_revoke_stale_hints() {
        let mut ready = Ready::new(vec![2, 0, 3, 1, 4], &[0, 3], 2, 0, |_| false);
        assert_eq!(ready.pairs(0), 2);
        let busy = ready.take(0).unwrap();
        assert!(busy.index == 2 && !busy.predicted_wait);
        let ticket = ready.take(1).unwrap();
        assert!(ticket.index == 1 && !ticket.predicted_wait);
        let wait = ready.take(2).unwrap();
        assert!(wait.index == 0 && wait.predicted_wait);
        ready.finish(busy, false);
        let ticket = ready.take(2).unwrap();
        assert!(ticket.index == 4 && !ticket.predicted_wait);
        ready.finish(wait, false);
        assert_eq!(ready.pairs(2), 0);
        let ticket = ready.take(2).unwrap();
        assert!(ticket.index == 3 && ticket.predicted_wait);
        assert_eq!(ready.len(), 0);
        for (wall, cpu) in [(0, Some(0)), (99, Some(0)), (100, None), (120, Some(25))] {
            assert!(!waiting(wall, cpu));
        }
        assert!(waiting(100, Some(20)));
    }

    #[test]
    fn a_single_class_or_fixed_pool_preserves_the_original_order() {
        for (indices, width) in [(vec![0, 1], 2), (vec![1], 0), (vec![], 3)] {
            let mut queue = Ready::new(vec![1, 0], &indices, width, 0, |_| false);
            assert_eq!(queue.pairs(0), 0);
            let ticket = queue.take(0).unwrap();
            assert!(ticket.index == 1 && !ticket.predicted_wait);
            let ticket = queue.take(1).unwrap();
            assert!(ticket.index == 0 && !ticket.predicted_wait);
        }
    }
}
