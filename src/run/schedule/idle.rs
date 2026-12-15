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

pub(super) struct Waiting<'a> {
    pub targets: &'a [Target],
    pub order: &'a [usize],
    pub deps: &'a [Vec<usize>],
    pub results: &'a [Value],
    pub deadline: Instant,
}

impl Waiting<'_> {
    fn eligible(&self, pool: &Pool<'_>, started: &[bool], i: usize) -> bool {
        !started[i]
            && self.deps[i].iter().all(|&p| self.results[p]["ok"] == true)
            && pool.can_overlap(i, self.targets)
    }

    pub fn watch(&self, pool: &Pool<'_>, started: &[bool]) -> Option<usize> {
        let quota = pool.idle_quota(self.targets)?;
        (Instant::now() < self.deadline
            && self.order.iter().any(|&i| self.eligible(pool, started, i)))
        .then_some(quota)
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
        if pool.idle_quota(self.targets) != Some(grant.quota) {
            return None;
        }
        for &i in self.order {
            if !self.eligible(pool, started, i) {
                continue;
            }
            if Instant::now() >= self.deadline {
                break;
            }
            started[i] = true;
            pool.active.push(i);
            pending.push(i);
            if pending.len() == grant.count || pool.idle_quota(self.targets).is_none() {
                break;
            }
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
