//! Use the whole Linux cgroup as a second check. Waiting on a busy
//! subprocess (or work in a sibling step) must not look like idle time.
use crate::command::Cost;

pub(in crate::run::ci) struct Wait {
    pub charged_us: u64,
    pub spare: bool,
}

pub(in crate::run::ci) fn pool_wait(
    ms: u128,
    workers: usize,
    cost: Cost,
    sample: impl FnOnce() -> Option<(u64, u64)>,
) -> Option<Wait> {
    let command = cost.cpu_us?;
    if ms < 1000 || command == 0 || !cost.blocked {
        return None;
    }
    let (group, lost) = sample()?;
    let elapsed = ms * 1000;
    let lost = u128::from(lost);
    if group == 0 || lost * 10 > elapsed {
        return None;
    }
    // Subtract stalls even below the veto threshold. Only a wider pool
    // using <=10% of one CPU per worker can earn a second increase.
    let available = (elapsed - lost) * workers as u128;
    let charged_us = group.max(command);
    (u128::from(charged_us) * 5 <= available).then_some(Wait {
        charged_us,
        spare: u128::from(charged_us) * 10 <= available,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn use_every_descendant_and_exclude_stalls_before_a_second_increase() {
        let signal = Cost {
            cpu_us: Some(352_000),
            blocked: true,
            ..Cost::default()
        };
        let measure = |used| pool_wait(2000, 2, signal, || Some((used, 100_000))).unwrap();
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
        let wait = |workers, ms, cost, sample| pool_wait(ms, workers, cost, || sample).is_some();
        assert!(wait(2, 1000, signal, Some((360_000, 100_000))));
        assert!(!wait(1, 1000, signal, Some((360_000, 100_000))));
        assert!(!wait(2, 1000, signal, Some((360_001, 100_000))));
        assert!(!wait(2, 1000, signal, Some((360_000, 100_001))));
        assert!(!wait(2, 1000, signal, Some((400_001, 0))));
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
                cpu_us: Some(400_001),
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
