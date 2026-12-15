//! Same-size groups use an ordinary stack. For different estimates each
//! node holds the cheapest remaining group below it. A right-first descent
//! finds the earliest fitting rank in logarithmic time, even behind many
//! large groups. Removing one group updates only its ancestors.

#[derive(Default)]
pub(super) struct Stack {
    items: Vec<(usize, usize)>,
    min: Vec<u64>,
    removed: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Head {
    pub rank: usize,
    pos: usize,
    pub copy: bool,
}

impl Stack {
    pub fn push(&mut self, entry: (usize, usize)) {
        self.items.push(entry);
    }

    pub fn len(&self) -> usize {
        self.items.len() - self.removed
    }

    pub fn weigh(&mut self, costs: &[u64]) {
        if self.items.is_empty() {
            return;
        }
        let base = self.items.len().next_power_of_two();
        self.min = vec![u64::MAX; 2 * base];
        for (i, &(_, index)) in self.items.iter().enumerate() {
            self.min[base + i] = costs[index];
        }
        for i in (1..base).rev() {
            self.update(i);
        }
    }

    fn update(&mut self, i: usize) {
        self.min[i] = self.min[2 * i].min(self.min[2 * i + 1]);
    }

    pub fn head(&self, room: u64, copy: bool) -> Option<Head> {
        let pos = if self.min.is_empty() {
            self.items.len().checked_sub(1)?
        } else {
            // Even an unbounded pool must skip removed and padding leaves.
            let room = room.min(u64::MAX - 1);
            if self.min[1] > room {
                return None;
            }
            let base = self.min.len() / 2;
            let mut node = 1;
            while node < base {
                let right = node * 2 + 1;
                node = if self.min[right] <= room {
                    right
                } else {
                    right - 1
                };
            }
            node - base
        };
        Some(Head {
            rank: self.items[pos].0,
            pos,
            copy,
        })
    }

    pub fn remove(&mut self, head: Head) -> (usize, u64) {
        if self.min.is_empty() {
            return (self.items.pop().expect("selected nonempty stack").1, 0);
        }
        let mut node = self.min.len() / 2 + head.pos;
        let cost = std::mem::replace(&mut self.min[node], u64::MAX);
        while node > 1 {
            node /= 2;
            self.update(node);
        }
        self.removed += 1;
        (self.items[head.pos].1, cost)
    }
}
