//! Interleave groups which spent most of a successful run waiting with
//! groups that need a CPU. Keep longest-first order inside each class.
use super::lanes::Lanes;

/// Allow for coarse Linux accounting. An absent measurement says nothing
/// about a group's CPU cost. Treat short commands conservatively too.
pub(super) fn waiting(ms: u64, cpu: Option<u64>) -> bool {
    ms >= 100 && cpu.is_some_and(|used| used <= ms / 5)
}

pub(super) struct Ready {
    normal: Vec<usize>,
    waits: Vec<usize>,
    running_waits: usize,
    width: usize,
    pub paired: usize,
}

impl Ready {
    pub fn new(mut order: Vec<usize>, waits: &[usize], width: usize) -> Self {
        order.reverse();
        let (normal, waits) = if width > 0 && !waits.is_empty() && waits.len() < order.len() {
            order
                .into_iter()
                .partition(|i| waits.binary_search(i).is_err())
        } else {
            (order, Vec::new())
        };
        Self {
            normal,
            waits,
            width,
            running_waits: 0,
            paired: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.normal.len() + self.waits.len()
    }

    fn pairs(&self, running: usize) -> usize {
        let waiting = self.waits.len() + self.running_waits;
        let normal = self.normal.len() + (running - self.running_waits);
        self.width.min(waiting).min(normal)
    }

    pub fn limit(&self, running: usize, lanes: &Lanes) -> usize {
        lanes.allowed(self.pairs(running))
    }

    // Fill the CPU reservation first. A prediction can never be spent
    // launching an extra CPU-heavy group when its partner has finished.
    pub fn take(&mut self, running: usize) -> (usize, bool) {
        let busy = running - self.running_waits;
        if self.normal.is_empty() || (!self.waits.is_empty() && busy >= self.width) {
            self.running_waits += 1;
            self.paired += usize::from(busy > 0 && self.width > 0);
            (self.waits.pop().unwrap(), true)
        } else {
            (self.normal.pop().unwrap(), false)
        }
    }

    pub fn finish(&mut self, predicted_wait: bool, still_waiting: bool) {
        if predicted_wait {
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
    fn lend_only_to_distinct_complementary_groups_and_revoke_stale_hints() {
        let mut ready = Ready::new(vec![2, 0, 3, 1, 4], &[0, 3], 2);
        assert_eq!(ready.pairs(0), 2);
        assert_eq!(ready.take(0), (2, false));
        assert_eq!(ready.take(1), (1, false));
        assert_eq!(ready.take(2), (0, true));
        ready.finish(false, false);
        assert_eq!(ready.take(2), (4, false));
        ready.finish(true, false);
        assert_eq!(ready.pairs(2), 0);
        assert_eq!(ready.take(2), (3, true));
        assert_eq!(ready.len(), 0);
        for (wall, cpu) in [(0, Some(0)), (99, Some(0)), (100, None), (120, Some(25))] {
            assert!(!waiting(wall, cpu));
        }
        assert!(waiting(100, Some(20)));
    }

    #[test]
    fn a_single_class_or_fixed_pool_preserves_the_original_order() {
        for (indices, width) in [(vec![0, 1], 2), (vec![1], 0), (vec![], 3)] {
            let mut queue = Ready::new(vec![1, 0], &indices, width);
            assert_eq!(queue.pairs(0), 0);
            assert_eq!(queue.take(0), (1, false));
            assert_eq!(queue.take(1), (0, false));
        }
    }
}
