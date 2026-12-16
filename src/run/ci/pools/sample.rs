//! Use the whole Linux cgroup as a second check. Waiting on a busy
//! subprocess (or work in a sibling step) must not look like idle time.
use crate::{command::Cost, system::CommandCpu};

pub(in crate::run::ci) struct Wait {
    pub charged_us: u64,
    pub spare: bool,
    pub retain_only: bool,
}

// A worker using at most 30% of one available CPU projects to
// at most 60% after doubling. The second increase stays stricter.
pub(super) fn could_double(cpu_us: u64, available_us: u128, pair: Option<u16>) -> bool {
    let full = pair.map_or(1000, |s| 2 * u128::from(s));
    u128::from(cpu_us) * 10_000 <= available_us * 3 * full
}

pub(super) fn spare_for_quarter(cpu_us: u64, available_us: u128) -> bool {
    u128::from(cpu_us) * 10 <= available_us
}

pub(in crate::run::ci) fn pool_wait(
    ms: u128,
    workers: usize,
    cost: Cost,
    pair: Option<u16>,
    sample: impl FnOnce() -> Option<CommandCpu>,
) -> Option<Wait> {
    let command = cost.cpu_us?;
    if ms < 1000 || command == 0 || !cost.blocked {
        return None;
    }
    let CommandCpu {
        used: group,
        lost,
        stalled,
    } = sample()?;
    let elapsed = ms * 1000;
    let lost = u128::from(lost);
    let stalled = u128::from(stalled);
    if group == 0 || lost * 2 > elapsed || stalled * 5 > elapsed {
        return None;
    }
    let charged_us = group.max(command);
    if pair.is_some() {
        // Below one core, charge the full lost interval before testing
        // against the smaller quota. Limit this stricter path to two slots.
        let available = (elapsed - lost) * workers as u128;
        return (workers <= 2
            && stalled * 10 <= elapsed
            && could_double(charged_us, available, pair))
        .then_some(Wait {
            charged_us,
            retain_only: false,
            spare: false,
        });
    }
    // A synchronized burst can charge several CFS run queues at once.
    // Above 10%, permit only a proven width. Deduct at least the full
    // stall interval before charging the command and its siblings.
    let retain_only = lost * 10 > elapsed;
    let delay = stalled.max(lost.min(elapsed / 10));
    let available = (elapsed - delay) * workers as u128;
    could_double(charged_us, available, None).then_some(Wait {
        charged_us,
        retain_only,
        spare: spare_for_quarter(charged_us, available),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_pool_pays_for_all_lost_quota_before_it_can_split() {
        let signal = Cost {
            cpu_us: Some(50_000),
            blocked: true,
            ..Cost::default()
        };
        let measure = |workers, used, lost, stalled| {
            pool_wait(2000, workers, signal, Some(250), || {
                Some(CommandCpu {
                    used,
                    lost,
                    stalled,
                })
            })
        };
        // One second remains after the quota stall. Under half a CPU
        // a single worker can spend at most 150 ms in that remaining time.
        let first = measure(1, 150_000, 1_000_000, 200_000).unwrap();
        assert!(!first.retain_only && !first.spare);
        assert!(measure(1, 150_001, 1_000_000, 200_000).is_none());
        assert!(measure(2, 300_000, 1_000_000, 200_000).is_some());
        assert!(measure(2, 300_001, 1_000_000, 200_000).is_none());
        assert!(measure(1, 150_000, 1_000_001, 20_000).is_none());
        assert!(measure(1, 150_000, 780_000, 200_001).is_none());
        assert!(measure(3, 125_000, 0, 0).is_none());
    }

    #[test]
    fn modest_quota_bursts_can_only_request_retention_and_still_charge_stalls() {
        let signal = Cost {
            cpu_us: Some(296_000),
            blocked: true,
            ..Cost::default()
        };
        let sample = |used, lost, stalled| {
            pool_wait(2000, 2, signal, None, || {
                Some(CommandCpu {
                    used,
                    lost,
                    stalled,
                })
            })
        };
        assert!(!sample(675_000, 200_000, 190_000).unwrap().retain_only);
        assert!(sample(675_000, 200_001, 190_000).unwrap().retain_only);
        assert!(sample(960_000, 1_000_000, 400_000).unwrap().retain_only);
        assert!(sample(960_001, 1_000_000, 400_000).is_none());
        assert!(sample(675_000, 1_000_001, 100_000).is_none());
        assert!(sample(675_000, 650_000, 400_001).is_none());
    }

    #[test]
    fn use_every_descendant_and_exclude_stalls_before_a_second_increase() {
        let signal = Cost {
            cpu_us: Some(352_000),
            blocked: true,
            ..Cost::default()
        };
        let measure = |used| {
            pool_wait(2000, 2, signal, None, || {
                Some(CommandCpu {
                    used,
                    lost: 100_000,
                    stalled: 100_000,
                })
            })
            .unwrap()
        };
        assert_eq!(measure(1).charged_us, 352_000);
        assert!(measure(380_000).spare);
        assert!(!measure(380_001).spare);
    }

    #[test]
    fn only_long_voluntary_waits_with_low_whole_group_usage_can_widen_a_pool() {
        let signal = Cost {
            cpu_us: Some(360_000),
            blocked: true,
            ..Cost::default()
        };
        let wait = |workers, ms, cost, sample: Option<(u64, u64)>| {
            pool_wait(ms, workers, cost, None, || {
                sample.map(|(used, lost)| CommandCpu {
                    used,
                    lost,
                    stalled: lost,
                })
            })
            .is_some_and(|s| !s.retain_only)
        };
        assert!(wait(2, 1000, signal, Some((360_000, 100_000))));
        assert!(!wait(1, 1000, signal, Some((360_000, 100_000))));
        assert!(wait(2, 1000, signal, Some((540_000, 100_000))));
        assert!(!wait(2, 1000, signal, Some((540_001, 100_000))));
        assert!(!wait(2, 1000, signal, Some((360_000, 100_001))));
        assert!(!wait(2, 1000, signal, Some((600_001, 0))));
        assert!(!wait(2, 1000, signal, None));
        for other in [
            Cost {
                blocked: false,
                ..signal
            },
            Cost {
                cpu_us: None,
                ..signal
            },
            Cost {
                cpu_us: Some(0),
                ..signal
            },
            Cost {
                cpu_us: Some(600_001),
                ..signal
            },
        ] {
            assert!(!wait(2, 1000, other, Some((360_000, 0))));
        }
        let tiny = Cost {
            cpu_us: Some(12_000),
            ..signal
        };
        assert!(!wait(4, 999, tiny, Some((12_001, 0))));
        assert!(!wait(4, 2000, tiny, Some((12_001, 200_001))));
        assert!(!wait(4, 2000, tiny, Some((0, 0))));
        assert!(wait(4, 2000, tiny, Some((12_001, 0))));
    }
}
