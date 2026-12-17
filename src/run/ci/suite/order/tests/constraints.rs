//! Verify the conflict bound independently of the scheduler and its queues.
use super::{Limits, two};

#[test]
fn the_conflict_floor_matches_a_complete_subset_search() {
    const N: usize = 6;
    let times = [9, 7, 5, 4, 13, 10];
    for costs in [
        [80, 80, 81, 79, 20, 145],
        [22, 65, 112, 118, 45, 95],
        [15, 11, 30, 95, 20, 25],
    ] {
        for mask in 0..1 << N {
            let writers: Vec<_> = (0..N).map(|i| mask & (1 << i) != 0).collect();
            let limits = Limits {
                costs: &costs,
                writers,
                copies: 1,
                ..two()
            };
            let mut best = 0;
            'set: for subset in 1..1 << N {
                let mut span = 0;
                for i in 0..N {
                    if subset & (1 << i) == 0 {
                        continue;
                    }
                    for j in 0..i {
                        if subset & (1 << j) != 0
                            && costs[i] + costs[j] <= limits.memory
                            && !(limits.writers[i] && limits.writers[j])
                        {
                            continue 'set;
                        }
                    }
                    span += times[i];
                }
                best = best.max(span);
            }
            let writers = times
                .iter()
                .enumerate()
                .filter(|(i, _)| limits.writers[*i])
                .map(|(_, x)| *x)
                .sum();
            assert_eq!(limits.conflict_floor(&times).max(writers), best);
        }
    }
}

#[test]
fn whole_group_floor_includes_multiple_rounds_and_a_copy_cap() {
    let times = [2, 3, 3, 3, 4, 4, 5];
    let limits = Limits {
        base: 3,
        ceiling: 3,
        ..two()
    };
    // At least three of the seven groups occupy the same slot.
    assert_eq!(limits.whole_floor(3, &times), 8);
    let writers = Limits {
        writers: vec![true; times.len()],
        copies: 2,
        ..limits
    };
    // Four groups must use one copy slot. At least eleven time units.
    assert_eq!(writers.whole_floor(3, &times), 11);
    assert_eq!(writers.whole_floor(1, &times), 24);
}

#[test]
fn keep_the_existing_priority_when_only_a_precise_time_estimate_wins() {
    let limits = Limits {
        costs: &[40, 40, 120, 40, 72],
        ..two()
    };
    let times = [120, 110, 100, 90, 80];
    let order = [0, 1, 2, 3, 4];
    let proposal = limits.conflict_order(&order).unwrap();
    // Saving 20 ms relies on the estimated finish times. With equal
    // durations both orders need the same three rounds.
    assert_eq!(limits.finish_ms(&order, &times, 2), Some(290));
    assert_eq!(limits.finish_ms(&proposal, &times, 2), Some(270));
    assert_eq!(limits.finish_ms(&order, &[1; 5], 2), Some(3));
    assert_eq!(limits.finish_ms(&proposal, &[1; 5], 2), Some(3));
    assert_eq!(
        limits.plan(5, |i| Some(times[i]), &[], 0).1,
        super::Priority::Longest
    );
}
