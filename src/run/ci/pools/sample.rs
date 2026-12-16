//! Use the whole Linux cgroup as a second check. Waiting on a busy
//! subprocess (or work in a sibling step) must not look like idle time.
use crate::command::Cost;

pub(in crate::run::ci) fn pool_wait(
    ms: u128,
    workers: usize,
    cost: Cost,
    sample: impl FnOnce() -> Option<(u64, u64)>,
) -> bool {
    let Some(command) = cost.cpu_us else {
        return false;
    };
    if ms < 1000 || command == 0 || !cost.blocked {
        return false;
    }
    let Some((group, lost)) = sample() else {
        return false;
    };
    let elapsed = ms * 1000;
    let lost = u128::from(lost);
    // Veto stalls above 10%. Exclude them even below that ceiling.
    // Require at most 20% of one CPU per worker in the remaining time.
    group > 0
        && lost * 10 <= elapsed
        && u128::from(group.max(command)) * 5 <= (elapsed - lost) * workers as u128
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_long_voluntary_waits_with_low_whole_group_usage_can_widen_a_pool() {
        let signal = Cost {
            cpu_us: Some(360_000),
            blocked: true,
            ..Cost::default()
        };
        let wait = |workers, ms, cost, sample| pool_wait(ms, workers, cost, || sample);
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
