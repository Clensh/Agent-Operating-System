//! Let separate CI commands make progress while others are waiting.
//! A grant applies to one dispatch only. A completion always takes priority.
mod load;
#[cfg(test)]
mod tests;
use super::Pool;
use crate::run::admission::Target;
pub(super) use load::{Grant, Watch, wait};
use serde_json::Value;
use std::time::Instant;
const MIN_WAIT_MS: u64 = 64;

// A quiet window can end with every child waking at once. Widen only
// after an extra command finishes using at most 10% of one CPU. Reset
// the evidence when a phase drains.
#[derive(Clone, Copy, Default)]
pub(super) struct Evidence(bool);

impl Evidence {
    pub fn finish(&mut self, page: &Value, drained: bool) {
        if drained {
            self.0 = false;
        } else if page["overlap_cpu_percent"].is_number()
            && page["ok"] == true
            && let (Some(ms), Some(us)) = (page["elapsed_ms"].as_u64(), page["cpu_us"].as_u64())
            && ms >= MIN_WAIT_MS
            && us > 0
            && us <= ms.saturating_mul(100)
        {
            self.0 = true;
        }
    }
}

pub(super) struct Waiting<'a> {
    pub evidence: Evidence,
    pub targets: &'a [Target],
    pub order: &'a [usize],
    pub deps: &'a [Vec<usize>],
    pub results: &'a [Value],
    pub deadline: Instant,
}

impl Waiting<'_> {
    // Each extra step must still fit all the non-CPU reservations.
    fn pick(&self, pool: &Pool<'_>, started: &[bool]) -> Option<(usize, usize)> {
        let cpu = pool.idle_quota(self.targets)?;
        let mut ready = self
            .order
            .iter()
            .copied()
            .filter(|&i| self.eligible(pool, started, i));
        let width = cpu.div_ceil(1000);
        // Use the last successful run to choose among ready commands,
        // never as a substitute for this run's measured CPU grant.
        let waits = pool
            .active
            .iter()
            .filter(|&&i| self.targets[i].waited)
            .count();
        if waits > 0 {
            // A runnable process can exhaust a fractional quota before
            // another wakes. Schedule the most sensitive waits first,
            // then use what remains of longer waits for other work.
            let gap = pool.subcore_gap_us().unwrap_or(u64::MAX);
            if cpu < 1000 && gap > load::FIRST_SAMPLE_US {
                let sensitive = |&i: &usize| {
                    let t = &self.targets[i];
                    // One quota gap could cost more than 10% of this wait.
                    t.waited && t.expected_ms.is_none_or(|ms| gap > ms.saturating_mul(100))
                };
                let early = self.next_wait(ready.clone().filter(sensitive), width, waits);
                if early.is_some() || pool.active.iter().any(sensitive) {
                    if waits >= 2 && !self.evidence.0 {
                        return None;
                    }
                    let quiet = ready.filter(|&i| self.targets[i].waited);
                    return early
                        .or_else(|| self.next_wait(quiet, width, waits))
                        .map(|i| (cpu, i));
                }
            }
            // A whole stage can wake together. When every command was a
            // waiter, try one extra before expanding the stage any further.
            let busy = ready.clone().find(|&i| !self.targets[i].waited);
            if !self.evidence.0 && waits > width && waits == pool.active.len() && busy.is_none() {
                return None;
            }
            let companion = busy.filter(|_| pool.active.len() - waits < width);
            if waits < 2 * width
                && let Some(i) = self.next_wait(ready.clone(), width, waits)
                && companion.is_none_or(|j| pool.room_after(i, j))
            {
                return Some((cpu, i));
            }
            if let Some(i) = companion {
                return Some((cpu, i));
            }
            if !self.evidence.0 && waits >= 2 * width {
                return None;
            }
        }
        if pool.active.len() <= width || self.evidence.0 {
            return ready.next().map(|i| (cpu, i));
        }
        // Try one short check while the longer jobs wait. It must take at
        // most half the shortest active estimate. A missing estimate gives
        // a zero budget, so unknown commands keep the narrower limit.
        if pool.active.len() != width + 1 {
            return None;
        }
        let brief = pool
            .active
            .iter()
            .map(|&i| self.targets[i].expected_ms.unwrap_or_default())
            .min()?
            / 2;
        if brief < MIN_WAIT_MS {
            return None;
        }
        ready
            .filter_map(|i| {
                self.targets[i]
                    .expected_ms
                    .filter(|t| (MIN_WAIT_MS..=brief).contains(t))
                    .map(|t| (t, i))
            })
            .min_by_key(|&(t, _)| t)
            .map(|(_, i)| (cpu, i))
    }

    fn next_wait(
        &self,
        ready: impl Iterator<Item = usize> + Clone,
        width: usize,
        waits: usize,
    ) -> Option<usize> {
        let quiet = |&i: &usize| self.targets[i].waited;
        let mut options = ready.clone().filter(quiet);
        if waits != width || self.evidence.0 {
            return options.next();
        }
        // When a single runnable command can fill the quota, put long
        // waits alongside the CPU backlog. Otherwise a short wait can
        // establish current evidence while longer commands are in flight.
        if width == 1 && ready.filter(|i| !quiet(i)).nth(1).is_some() {
            return options.next();
        }
        options.min_by_key(|&i| {
            self.targets[i]
                .expected_ms
                .filter(|&t| t >= MIN_WAIT_MS)
                .unwrap_or(u64::MAX)
        })
    }

    fn eligible(&self, pool: &Pool<'_>, started: &[bool], i: usize) -> bool {
        !started[i]
            && self.deps[i].iter().all(|&p| self.results[p]["ok"] == true)
            && pool.can_overlap(i, self.targets)
    }

    pub fn watch(&self, pool: &Pool<'_>, started: &[bool]) -> Option<Watch> {
        if Instant::now() >= self.deadline {
            return None;
        }
        let (quota, _) = self.pick(pool, started)?;
        Some(Watch {
            quota,
            predicted: pool.active.iter().any(|&i| self.targets[i].waited),
            share: pool.shares_remainder(),
        })
    }

    // Only the same active set at the same quota can spend a sample.
    // Always give ordinary launches first choice of newly available slots.
    pub fn apply(
        &self,
        grant: Option<Grant>,
        pool: &mut Pool<'_>,
        started: &mut [bool],
        pending: &mut Vec<usize>,
    ) -> Option<u32> {
        let grant = grant.filter(|_| pending.is_empty())?;
        // At most two previously quiet commands can share one measured
        // idle core. Never split the last fractional slot or a busy grant.
        if grant.fractional && !pool.shares_remainder() {
            return None;
        }
        let mut units = grant.count * 2;
        while units > 0 && pending.len() < grant.count + 2 {
            let Some((quota, i)) = self.pick(pool, started) else {
                break;
            };
            if quota != grant.quota || Instant::now() >= self.deadline {
                break;
            }
            let cost = if self.targets[i].waited && grant.quota >= 1000 && !grant.fractional {
                1
            } else {
                2
            };
            if cost > units {
                break;
            }
            units -= cost;
            started[i] = true;
            pool.active.push(i);
            pending.push(i);
        }
        (!pending.is_empty()).then_some(grant.percent)
    }
}
