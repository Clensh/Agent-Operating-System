//! Lower bounds for placing the very same measured group intervals.
//! No CPU frequencies, process counts or instruction costs are assumed.
use super::{Limits, Priority};
use crate::run::ci::manifest::MAX_LANES;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Floor {
    longest: u64,
    work: u64,
    slots: u64,
    copies: u64,
    memory: u64,
    conflicts: u64,
    whole: u64,
}

impl Floor {
    pub(super) fn bound(&self) -> u64 {
        self.longest
            .max(self.slots)
            .max(self.copies)
            .max(self.memory)
            .max(self.conflicts)
            .max(self.whole)
    }
}

impl Limits<'_> {
    pub(super) fn floor(&self, width: usize, spans: &[u64]) -> Floor {
        let mut floor = Floor::default();
        let mut area = 0u128;
        let mut limited = [0u64; MAX_LANES];
        for (i, &time) in spans.iter().enumerate() {
            floor.longest = floor.longest.max(time);
            floor.work += time;
            if self.writer(i) {
                floor.copies += time;
            }
            if !self.costs.is_empty() {
                let cost = self.costs[i];
                area += u128::from(time) * u128::from(cost);
                let slots = self.memory / cost;
                if slots < width as u64 {
                    limited[slots as usize] += time;
                }
            }
        }
        floor.slots = floor.work.div_ceil(width as u64);
        floor.copies = floor.copies.div_ceil(self.copies.max(1) as u64);
        floor.memory = area.div_ceil(u128::from(self.memory)) as u64;
        // Groups requiring more than 1/(n+1) of RAM can occupy at most
        // n slots in total. Large indivisible reservations leave gaps
        // that the ordinary time × memory bound cannot capture.
        let mut work = 0;
        for (n, used) in limited[..width].iter().enumerate().skip(1) {
            work += used;
            floor.memory = floor.memory.max(work.div_ceil(n as u64));
        }
        floor.conflicts = self.conflict_floor(spans);
        floor.whole = self.whole_floor(width, spans);
        floor
    }

    pub fn report(&self, suite: &mut Value, elapsed: Duration, spans: &[u64], priority: Priority) {
        if spans.len() < 2 || suite["skipped"] != 0 {
            return;
        }
        let floor = self.floor(self.ceiling, spans);
        let mut schedule = json!({
            "base":self.base,"ceiling":self.ceiling,
            "execution_us":elapsed.as_micros(),"work_us":floor.work,
            "slot_floor_us":floor.slots,"longest_us":floor.longest
        });
        if floor.memory > 0 {
            schedule["memory_floor_us"] = json!(floor.memory);
        }
        if floor.copies > 0 {
            schedule["copy_floor_us"] = json!(floor.copies);
        }
        if floor.conflicts > floor.longest {
            schedule["conflict_floor_us"] = json!(floor.conflicts);
        }
        if floor.whole > floor.longest {
            schedule["whole_group_floor_us"] = json!(floor.whole);
        }
        let name = match priority {
            Priority::Waves { before, after } => {
                schedule["prior_waves"] = json!(before);
                schedule["predicted_waves"] = json!(after);
                "conflict_waves"
            }
            Priority::Conflicts {
                original_ms,
                chosen_ms,
                before,
                after,
            } => {
                schedule["longest_first_ms"] = json!(original_ms);
                schedule["predicted_ms"] = json!(chosen_ms);
                schedule["prior_waves"] = json!(before);
                schedule["predicted_waves"] = json!(after);
                "conflict_first"
            }
            Priority::Longest => "longest_first",
            Priority::Paired => "wait_pairing",
            Priority::Constrained {
                original_ms,
                chosen_ms,
            } => {
                schedule["longest_first_ms"] = json!(original_ms);
                schedule["predicted_ms"] = json!(chosen_ms);
                "resource_first"
            }
        };
        schedule["order"] = json!(name);
        suite["lower_bound_us"] = json!(floor.bound());
        suite["schedule"] = schedule;
    }
}
