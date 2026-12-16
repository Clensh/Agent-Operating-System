//! Issue short-lived grants only while the whole cgroup has spare CPU.
use crate::system::CpuSample;
use std::{future::Future, pin::pin, time::Duration};

const LAUNCH: Duration = Duration::from_millis(8);
const FIRST: Duration = Duration::from_millis(24);
const STEADY: Duration = Duration::from_millis(500);
pub(super) const FIRST_SAMPLE_US: u64 = LAUNCH.saturating_add(FIRST).as_micros() as u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::run::schedule) struct Watch {
    pub(super) quota: usize,
    pub(super) predicted: bool,
    pub(super) share: bool,
}

#[derive(Clone, Copy)]
pub(in crate::run::schedule) struct Grant {
    pub(super) quota: usize,
    pub(super) count: usize,
    pub(super) percent: u32,
    pub(super) fractional: bool,
}

impl Watch {
    fn grant(self, used: Option<u32>, contended: bool) -> Option<Grant> {
        if contended {
            return None;
        }
        let quota = self.quota;
        let percent = used.filter(|&n| n <= 70)?;
        let slack = (100 - percent as usize) * quota / 100;
        let (count, fractional) = if percent <= 15 {
            ((quota / 1000).max(1), false)
        } else if percent <= 55 && slack >= 1000 {
            (slack / 1000, false)
        } else if self.predicted
            && self.share
            && quota % 1000 >= 400
            && (400..1000).contains(&slack)
        {
            (1, true)
        } else {
            return None;
        };
        Some(Grant {
            quota,
            count,
            percent,
            fractional,
        })
    }
}

pub(in crate::run::schedule) async fn wait<T>(
    next: impl Future<Output = Option<T>>,
    watch: Option<Watch>,
) -> (Option<T>, Option<Grant>) {
    let Some(watch) = watch.filter(|_| cfg!(target_os = "linux")) else {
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
    let mut interval = if watch.predicted {
        Duration::from_millis(8)
    } else {
        FIRST
    };
    loop {
        if let Ok(finished) = tokio::time::timeout(interval, next.as_mut()).await {
            return (finished, None);
        }
        let Some(load) = sample.read(watch.quota) else {
            return (next.await, None);
        };
        if let Some(grant) = watch.grant(load.percent, load.contended) {
            return (None, Some(grant));
        }
        interval = STEADY.min(interval * 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spare(quota: usize, used: Option<u32>, contended: bool, share: bool) -> usize {
        Watch {
            quota,
            predicted: true,
            share,
        }
        .grant(used, contended)
        .map_or(0, |g| g.count)
    }
    #[test]
    fn lend_a_shared_remainder_to_a_known_wait_only_with_clear_headroom() {
        let count = |q, percent, share| spare(q, percent, false, share);
        assert_eq!(count(1500, Some(67), true), 1);
        assert_eq!(count(1500, Some(67), false), 0);
        assert_eq!(count(1500, Some(72), true), 0);
        assert_eq!(count(1200, Some(67), true), 0);
        assert_eq!(count(1500, None, true), 0);
        assert_eq!(spare(1500, Some(67), true, true), 0);
        assert_eq!(count(2000, Some(67), true), 0);
        let sample = Watch {
            quota: 1500,
            predicted: false,
            share: true,
        };
        assert!(sample.grant(Some(67), false).is_none());
        let known = Watch {
            predicted: true,
            ..sample
        };
        assert!(known.grant(Some(67), false).unwrap().fractional);
        assert!(!known.grant(Some(10), false).unwrap().fractional);
    }

    #[test]
    fn lend_only_the_measured_slack_and_never_rounded_up_cpu_time() {
        for quota in [250, 500, 1000, 1500, 2000, 8000] {
            for cpu in [None, Some(99), Some(132)] {
                assert_eq!(spare(quota, cpu, false, false), 0);
            }
            assert_eq!(spare(quota, Some(0), true, false), 0);
            assert_eq!(spare(quota, Some(0), false, false), (quota / 1000).max(1));
        }
        assert_eq!(spare(500, Some(18), false, false), 0);
        assert_eq!(spare(1000, Some(35), false, false), 0);
        assert_eq!(spare(1500, Some(45), false, false), 0);
        assert_eq!(spare(2000, Some(50), false, false), 1);
        assert_eq!(spare(8000, Some(50), false, false), 4);
    }
}
