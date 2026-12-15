//! Let separate CI commands make progress while others are waiting.
//! A grant applies to one dispatch only. A completion always takes priority.
use super::Pool;
use crate::{run::admission::Target, system::CpuSample};
use serde_json::Value;
use std::{
    future::Future,
    pin::pin,
    time::{Duration, Instant},
};

const LAUNCH: Duration = Duration::from_millis(8);
const FIRST: Duration = Duration::from_millis(24);
const STEADY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
pub(super) struct Grant {
    pub quota: usize,
    pub count: usize,
    pub percent: u32,
}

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

    fn eligible(&self, pool: &Pool<'_>, started: &[bool], i: usize) -> bool {
        !started[i]
            && self.deps[i].iter().all(|&p| self.results[p]["ok"] == true)
            && pool.can_overlap(i, self.targets)
    }

    pub fn watch(&self, pool: &Pool<'_>, started: &[bool]) -> Option<usize> {
        if Instant::now() >= self.deadline {
            return None;
        }
        self.pick(pool, started).map(|(cpu, _)| cpu)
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
        while pending.len() < grant.count {
            let Some((quota, i)) = self.pick(pool, started) else {
                break;
            };
            if quota != grant.quota || Instant::now() >= self.deadline {
                break;
            }
            started[i] = true;
            pool.active.push(i);
            pending.push(i);
        }
        (!pending.is_empty()).then_some(grant.percent)
    }
}

fn spare(quota: usize, used: Option<u32>, contended: bool) -> usize {
    if contended {
        return 0;
    }
    match used {
        Some(0..=15) => (quota / 1000).max(1),
        Some(cpu @ 16..=55) => (100 - cpu as usize) * quota / 100_000,
        _ => 0,
    }
}

pub(super) async fn wait<T>(
    next: impl Future<Output = Option<T>>,
    quota: Option<usize>,
) -> (Option<T>, Option<Grant>) {
    let Some(cpu) = quota.filter(|_| cfg!(target_os = "linux")) else {
        return (next.await, None);
    };
    // Avoid reading cgroup files for very short commands. The first
    // window measures a running process, after the initial fork.
    let mut next = pin!(next);
    if let Ok(finished) = tokio::time::timeout(LAUNCH, next.as_mut()).await {
        return (finished, None);
    }
    let Some(mut sample) = CpuSample::for_commands() else {
        return (next.await, None);
    };
    let mut interval = FIRST;
    loop {
        if let Ok(finished) = tokio::time::timeout(interval, next.as_mut()).await {
            return (finished, None);
        }
        let Some(load) = sample.read(cpu) else {
            return (next.await, None);
        };
        let spare = spare(cpu, load.percent, load.contended);
        if let Some(percent) = load.percent
            && spare > 0
        {
            return (
                None,
                Some(Grant {
                    quota: cpu,
                    count: spare,
                    percent,
                }),
            );
        }
        interval = STEADY.min(interval * 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lend_only_the_measured_slack_and_never_rounded_up_cpu_time() {
        for quota in [250, 500, 1000, 1500, 2000, 8000] {
            for cpu in [None, Some(99), Some(132)] {
                assert_eq!(spare(quota, cpu, false), 0);
            }
            assert_eq!(spare(quota, Some(0), true), 0);
            assert_eq!(spare(quota, Some(0), false), (quota / 1000).max(1));
        }
        assert_eq!(spare(500, Some(18), false), 0);
        assert_eq!(spare(1000, Some(35), false), 0);
        assert_eq!(spare(1500, Some(45), false), 0);
        assert_eq!(spare(2000, Some(50), false), 1);
        assert_eq!(spare(8000, Some(50), false), 4);
    }
}
