//! Bounds for indivisible groups. These use observed durations, never
//! estimates of the CPU speed or how efficiently a child program runs.
use super::Limits;
use std::cmp::Reverse;

// A small graph permits checking every pair without a persistent matrix.
// Bigger suites retain all linear bounds and the whole-group bound.
pub(super) const MAX_CONFLICT_GROUPS: usize = 128;

impl Limits<'_> {
    fn exclusive(&self, i: usize) -> bool {
        self.copies == 1 && self.writer(i)
    }

    fn excludes(&self, i: usize, j: usize) -> bool {
        (self.exclusive(i) && self.exclusive(j))
            || self.costs[i] > self.memory.saturating_sub(self.costs[j])
    }

    pub(super) fn conflict_order(&self, order: &[usize]) -> Option<Vec<usize>> {
        let n = self.costs.len();
        if !(3..=MAX_CONFLICT_GROUPS).contains(&n) {
            return None;
        }
        let mut counts = vec![0; n];
        for i in 1..n {
            for j in 0..i {
                if self.excludes(i, j) {
                    counts[i] += 1;
                    counts[j] += 1;
                }
            }
        }
        let mut ids = order.to_vec();
        ids.sort_by_key(|&i| Reverse(counts[i]));
        (ids != order).then_some(ids)
    }

    pub(super) fn conflict_floor(&self, spans: &[u64]) -> u64 {
        if self.costs.is_empty() || spans.len() > MAX_CONFLICT_GROUPS {
            return 0;
        }
        // In any set of pairwise incompatible groups choose the cheapest
        // group i without an exclusive copy. Every other ordinary member
        // costs at least that much and conflicts with i. A writer that
        // conflicts with i therefore also conflicts with every one of them.
        // Exclusive writers already conflict with each other. A set of only
        // writers is covered separately by the writable-copy bound.
        let mut best = 0;
        for (i, &time) in spans.iter().enumerate() {
            if self.exclusive(i) {
                continue;
            }
            let mut total = time;
            for (j, &other) in spans.iter().enumerate() {
                if i != j
                    && (self.exclusive(j) || self.costs[j] >= self.costs[i])
                    && self.excludes(i, j)
                {
                    total += other;
                }
            }
            best = best.max(total);
        }
        best
    }

    pub(super) fn whole_floor(&self, width: usize, spans: &[u64]) -> u64 {
        let mut slots = width;
        if let Some(min) = self.costs.iter().copied().min() {
            slots = slots.min((self.memory / min) as usize);
        }
        if !self.writers.is_empty() {
            slots = slots.min(self.copies + self.writers.iter().filter(|&&w| !w).count());
        }
        if slots <= 1 {
            return spans.iter().sum();
        }
        if spans.len() <= slots {
            return 0;
        }

        // Among the k*slots + 1 longest groups, one slot must run at
        // least k+1 of them. Even its shortest possible assignment takes
        // the sum of the k+1 shortest durations in this prefix.
        let mut longest = spans.to_vec();
        longest.sort_unstable_by_key(|&time| Reverse(time));
        let (mut begin, mut sum, mut best) = (0, 0, 0);
        for (i, &time) in longest.iter().enumerate() {
            sum += time;
            if i % slots == 0 {
                while begin < i - i / slots {
                    sum -= longest[begin];
                    begin += 1;
                }
                best = best.max(sum);
            }
        }
        best
    }
}
