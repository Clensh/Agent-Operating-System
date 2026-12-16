//! Use counts and unsuccessful searches to rule out bytes for the rest
//! of this chunk. Nothing about its contents survives into the next one.
use super::{Mask, Query};

#[path = "histogram.rs"]
mod histogram;
#[cfg(any(test, target_arch = "x86_64"))]
#[path = "packed.rs"]
mod packed;

#[derive(Clone, Copy)]
pub(crate) struct Check {
    pub(super) query: Query,
    pub(super) mask: Mask,
    pub value: u64,
}

impl Check {
    pub const fn new(query: Query, mask: Mask) -> Self {
        Self {
            query,
            mask,
            value: 0,
        }
    }

    pub(crate) fn full_scan(&self) -> bool {
        self.query == Query::Count
    }

    pub(in super::super) fn combined(&mut self, table: &super::super::runs::Table, offset: usize) {
        if self.finished() {
            return;
        }
        let contains = |b| super::contains(&self.mask, b);
        let part = match self.query {
            Query::Count => table
                .values()
                .filter(|&b| contains(b))
                .map(|b| table.frequency(b))
                .sum(),
            Query::Find { outside, reverse } => table.locate(reverse, |b| contains(b) != outside),
        };
        self.accept(part, offset)
    }

    fn finished(&self) -> bool {
        self.value != 0 && matches!(self.query, Query::Find { reverse: false, .. })
    }

    fn accept(&mut self, part: u64, offset: usize) {
        if self.query == Query::Count {
            self.value += part;
        } else if part != 0 {
            self.value = offset as u64 + part;
        }
    }
}

struct Possible(Mask);

impl Possible {
    fn record(&mut self, check: &mut Check, count: u64, len: u64) {
        if count == 0 || count == len {
            self.restrict(&check.mask, count == len);
        }
        check.value += count;
    }

    fn restrict(&mut self, mask: &Mask, inside: bool) {
        for (bits, &members) in self.0.iter_mut().zip(mask) {
            *bits &= if inside { members } else { !members };
        }
    }

    // Some(true) means every byte left is a member. Some(false) means none is.
    fn uniform(&self, mask: &Mask) -> Option<bool> {
        if self.0.iter().zip(mask).all(|(&a, &b)| a & b == 0) {
            Some(false)
        } else if self.0.iter().zip(mask).all(|(&a, &b)| a & !b == 0) {
            Some(true)
        } else {
            None
        }
    }
}

fn complementary(x: &Mask, y: &Mask) -> bool {
    x.iter().zip(y).all(|(&a, &b)| a == !b)
}

fn redundant(previous: Option<&Mask>, next: &Mask) -> bool {
    previous.is_some_and(|p| p == next || complementary(p, next))
}

fn reuse(previous: Option<(&Mask, u64)>, mask: &Mask, len: u64) -> Option<u64> {
    let (other, n) = previous?;
    if other == mask {
        Some(n)
    } else if complementary(other, mask) {
        Some(len - n)
    } else {
        None
    }
}

pub(crate) fn extend(checks: &mut [Check], data: &[u8], offset: usize) {
    // Repeated masks repay the search for duplicates sooner on x86.
    let min_bytes = if cfg!(target_arch = "x86_64") {
        512
    } else {
        4096
    };
    if data.len() >= min_bytes
        && (8..=super::super::batch::MAX_CHECKS).contains(&checks.len())
        && coalesce(checks, data, offset).is_some()
    {
        return;
    }
    distinct(checks, data, offset)
}

// Equal checks can be far apart in the request. Work on this chunk only,
// then apply each answer to its own running count or search position.
#[inline(never)]
fn coalesce(checks: &mut [Check], data: &[u8], offset: usize) -> Option<()> {
    use super::super::batch::MAX_CHECKS;
    let mut slots = [0_u8; MAX_CHECKS];
    let mut unique = [Check::new(Query::Count, [0; 32]); MAX_CHECKS];
    let mut n = 0;
    for (slot, c) in slots.iter_mut().zip(checks.iter()) {
        if c.finished() {
            continue;
        }
        if let Some(i) = unique
            .iter()
            .take(n)
            .position(|q| q.query == c.query && q.mask == c.mask)
        {
            *slot = i as u8;
        } else {
            *slot = n as u8;
            *unique.get_mut(n)? = Check::new(c.query, c.mask);
            n += 1;
        }
    }
    if n == checks.len() {
        return None;
    }
    let selected = unique.get_mut(..n)?;
    distinct(selected, data, 0);
    for (c, slot) in checks.iter_mut().zip(slots) {
        if !c.finished() {
            let value = selected
                .get(usize::from(slot))
                .map_or_else(|| c.query.run(&c.mask, data), |q| q.value);
            c.accept(value, offset);
        }
    }
    Some(())
}

fn distinct(checks: &mut [Check], data: &[u8], offset: usize) {
    if checks.len() < 2 || data.len() < 256 {
        for check in checks {
            if !check.finished() {
                check.accept(check.query.run(&check.mask, data), offset);
            }
        }
        return;
    }
    let n = data.len() as u64;
    let mut possible = if histogram::useful(checks, data.len()) {
        histogram::count(checks, data)
    } else {
        count(checks, data)
    };
    for c in checks {
        let Query::Find { outside, reverse } = c.query else {
            continue;
        };
        if c.finished() {
            continue;
        }
        let pos = match possible.uniform(&c.mask) {
            Some(inside) if inside == outside => 0,
            Some(_) => {
                if reverse {
                    n
                } else {
                    1
                }
            }
            None => c.query.run(&c.mask, data),
        };
        if pos == 0 {
            possible.restrict(&c.mask, outside);
        } else {
            c.accept(pos, offset);
        }
    }
}

fn count(checks: &mut [Check], data: &[u8]) -> Possible {
    let mut possible = Possible([255; 32]);
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    if checks.len() >= 2
        && (cfg!(target_arch = "x86_64") || data.len() >= 4096)
        && independent(checks)
    {
        // One packed pass covers up to four counts. An estimate of 1.5
        // scans balanced first-call and repeated costs in short-buffer trials.
        let cost = if cfg!(target_arch = "x86_64") && data.len() < 4096 {
            data.len() + data.len() / 2
        } else {
            data.len()
        };
        if super::vector::use_for(cost) {
            let mut it = checks.iter_mut().filter(|c| c.query == Query::Count);
            while let Some(a) = it.next() {
                // SAFETY: CPU and OS support for the vector kernel were
                // checked above, before dispatching any counts.
                unsafe {
                    match (it.next(), it.next(), it.next()) {
                        (Some(b), Some(c), Some(d)) => parallel([a, b, c, d], data, &mut possible),
                        (Some(b), Some(c), None) => parallel([a, b, c], data, &mut possible),
                        (Some(b), None, None) => parallel([a, b], data, &mut possible),
                        _ => parallel([a], data, &mut possible),
                    }
                }
            }
            return possible;
        }
        #[cfg(target_arch = "x86_64")]
        if data.len() < 4096
            && let Some(part) = packed::try_count(checks, data)
        {
            return part;
        }
    }
    let n = data.len() as u64;
    let mut previous = None;
    for c in checks.iter_mut().filter(|c| c.query == Query::Count) {
        let part = reuse(previous, &c.mask, n)
            .or_else(|| possible.uniform(&c.mask).map(|all| if all { n } else { 0 }))
            .unwrap_or_else(|| c.query.run(&c.mask, data));
        possible.record(c, part, n);
        previous = Some((&c.mask, part));
    }
    possible
}

// Keep the sequential shortcuts for repeated and complementary masks.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn independent(checks: &[Check]) -> bool {
    let mut previous = None;
    let mut multiple = false;
    for c in checks.iter().filter(|c| c.query == Query::Count) {
        if redundant(previous, &c.mask) {
            return false;
        }
        multiple = previous.is_some();
        previous = Some(&c.mask);
    }
    multiple
}

// Share each load and byte decode across up to four independent counts.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
unsafe fn parallel<const N: usize>(checks: [&mut Check; N], data: &[u8], possible: &mut Possible) {
    let masks = checks.each_ref().map(|c| &c.mask);
    // SAFETY: count checked CPU and OS support for this vector path.
    let values = unsafe { super::vector::counts(masks, data) };
    for (check, part) in checks.into_iter().zip(values) {
        possible.record(check, part, data.len() as u64);
    }
}
