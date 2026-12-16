//! Fold independent checks over the same bounded input chunks. No operation
//! carries state across a frame boundary or borrows the caller's data.
use super::reduce::{Op, Search};

#[cfg(target_arch = "x86_64")]
#[path = "fused.rs"]
mod fused;

pub(crate) const MAX_CHECKS: usize = 32;

#[derive(Clone, Copy)]
pub(crate) struct Check {
    op: Op,
    pub value: u64,
}

impl Check {
    pub fn new(op: Op) -> Self {
        let mut check = Self { op, value: 0 };
        check.reset();
        check
    }

    pub fn reset(&mut self) {
        self.value = match self.op {
            Op::And | Op::Min => 255,
            _ => 0,
        };
    }

    pub(super) fn full_scan(&self) -> bool {
        matches!(self.op, Op::Sum | Op::Count(_) | Op::Xor)
    }

    pub(super) fn combined(&mut self, table: &super::runs::Table, offset: usize) {
        if self.finished() {
            return;
        }
        let part = match self.op {
            Op::Count(b) => table.frequency(b),
            Op::Sum => table
                .values()
                .map(|b| u64::from(b) * table.frequency(b))
                .sum(),
            Op::Xor => table
                .values()
                .filter(|&b| !table.frequency(b).is_multiple_of(2))
                .fold(0, |x, b| x ^ u64::from(b)),
            Op::Or => table.values().fold(0, |x, b| x | u64::from(b)),
            Op::And => table.values().fold(255, |x, b| x & u64::from(b)),
            Op::Min => u64::from(table.values().min().unwrap_or(255)),
            Op::Max => u64::from(table.values().max().unwrap_or(0)),
            Op::Search(s) => table.locate(s.reverse, |b| s.matches(b)),
        };
        self.accept(part, offset)
    }

    fn finished(&self) -> bool {
        match self.op {
            Op::And | Op::Min => self.value == 0,
            Op::Or | Op::Max => self.value == 255,
            Op::Search(search) => !search.reverse && self.value != 0,
            _ => false,
        }
    }

    fn accept(&mut self, next: u64, offset: usize) {
        let v = self.value;
        self.value = match self.op {
            Op::Sum | Op::Count(_) => v + next,
            Op::Xor => v ^ next,
            Op::And => v & next,
            Op::Or => v | next,
            Op::Min => v.min(next),
            Op::Max => v.max(next),
            Op::Search(_) if next != 0 => offset as u64 + next,
            Op::Search(_) => v,
        };
    }
}

pub(crate) fn extend(checks: &mut [Check], data: &[u8], offset: usize) {
    if checks.len() <= 1 || data.len() < 1024 {
        for check in checks {
            if !check.finished() {
                check.accept(check.op.run(data), offset);
            }
        }
        return;
    }
    if checks.iter().all(|c| matches!(c.op, Op::Search(_))) {
        return search_all(checks, data, offset, &Domain::ALL);
    }
    #[cfg(target_arch = "x86_64")]
    // Smaller chunks generally fit in L1. Extra dispatch rarely pays
    // for itself there, especially with just two checks.
    if data.len() >= 32 << 10 && super::cpu::wide(data.len()) {
        // SAFETY: Host and OS support for AVX2 were checked above.
        return unsafe { fused::extend(checks, data, offset) };
    }
    aggregate(checks, data, offset, Domain::ALL, |op| op.run(data));
}

// Facts about one chunk only. A 256-bit mask records zero-frequency
// counts. No result or bound is cached across frames or calls.
struct Domain {
    low: u8,
    high: u8,
    absent: [u64; 4],
}

impl Domain {
    const ALL: Self = Self {
        low: 0,
        high: 255,
        absent: [0; 4],
    };

    fn observe(&mut self, op: Op, value: u64, n: usize) {
        match op {
            // Every byte contains all AND bits and only bits present in OR.
            Op::Min | Op::And => self.low = self.low.max(value as u8),
            Op::Max | Op::Or => self.high = self.high.min(value as u8),
            Op::Count(b) if value == 0 => self.absent[(b >> 6) as usize] |= 1 << (b & 63),
            Op::Count(b) if value == n as u64 => (self.low, self.high) = (b, b),
            _ => {}
        }
    }

    fn excludes(&self, search: Search) -> bool {
        let (byte, width) = search.predicate();
        search.excludes(self.low, self.high)
            || (width == 1 && self.absent[(byte >> 6) as usize] & (1 << (byte & 63)) != 0)
    }
}

#[inline(always)]
fn aggregate(
    checks: &mut [Check],
    data: &[u8],
    offset: usize,
    mut known: Domain,
    mut run: impl FnMut(Op) -> u64,
) {
    let mut searches = false;
    for check in checks.iter_mut() {
        if check.finished() {
            continue;
        }
        if let Op::Search(_) = check.op {
            searches = true;
            continue;
        }
        let value = run(check.op);
        known.observe(check.op, value, data.len());
        check.accept(value, offset);
    }
    if searches {
        search_all(checks, data, offset, &known);
    }
}

fn search_all(checks: &mut [Check], data: &[u8], offset: usize, known: &Domain) {
    // A miss in either direction also proves a miss from the other end.
    // Never reuse it across chunks, even within a single frame.
    let mut missed = None;
    for check in checks {
        if let Op::Search(search) = check.op
            && !check.finished()
            && missed != Some(search.predicate())
            && !known.excludes(search)
        {
            let pos = check.op.run(data);
            if pos == 0 {
                missed = Some(search.predicate());
            } else {
                check.accept(pos, offset);
            }
        }
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
