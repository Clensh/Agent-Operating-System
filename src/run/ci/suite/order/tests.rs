use super::{Limits, Priority};
use std::cmp::Reverse;

fn two() -> Limits<'static> {
    Limits {
        base: 2,
        ceiling: 2,
        memory: 160,
        costs: &[],
        copies: 0,
        writers: vec![],
    }
}

#[test]
fn stagger_incompatible_writers_and_memory_reservations_without_changing_the_caps() {
    let times = [120, 120, 110, 110];
    for space in [
        Limits {
            costs: &[40, 40, 120, 120],
            ..two()
        },
        Limits {
            copies: 1,
            writers: vec![false, false, true, true],
            ..two()
        },
    ] {
        let (mut schedule, pick) = space.plan(times.len(), |i| Some(times[i]), &[], 0);
        assert_eq!(
            pick,
            Priority::Constrained {
                original_ms: 340,
                chosen_ms: 240
            }
        );
        let one = schedule.claim(0, 160, |_| true).unwrap();
        assert_eq!(one.index, 2);
        let two = schedule.claim(1, 160, |_| true).unwrap();
        assert_eq!(two.index, 0);
        schedule.finish(two, false);
        assert_eq!(schedule.claim(1, 160, |_| true).unwrap().index, 1);
        schedule.finish(one, false);
        assert_eq!(schedule.claim(1, 160, |_| true).unwrap().index, 3);
    }
}

#[test]
fn leave_uniform_groups_unknown_costs_and_wait_hints_alone() {
    let times = [120, 120, 110, 110];
    let estimate = |i: usize| Some(times[i]);
    let space = Limits {
        costs: &[40, 40, 120, 120],
        ..two()
    };
    assert_eq!(two().plan(4, estimate, &[], 0).1, Priority::Longest);
    assert_eq!(space.plan(4, estimate, &[0, 1], 2).1, Priority::Paired);
    assert_eq!(
        space.plan(4, |i| (i != 2).then_some(times[i]), &[], 0).1,
        Priority::Longest
    );
    assert_eq!(space.plan(4, |_| None, &[], 0).1, Priority::Longest);
    assert_eq!(
        space.plan(4, |i| Some(times[i] / 100), &[], 0).1,
        Priority::Longest
    );
}

#[test]
fn count_indivisible_memory_groups_separately_from_writers() {
    let space = Limits {
        base: 3,
        ceiling: 3,
        costs: &[81, 81, 81, 20, 20],
        copies: 1,
        writers: vec![false, false, false, true, true],
        ..two()
    };
    let spans = [90, 70, 50, 80, 40];
    // Three >half-size groups have to run one at a time. The two
    // writers also run serially but they may overlap the large groups.
    assert_eq!(space.floor(3, spans.into_iter()).bound(), 210);
    assert_eq!(space.finish_ms(&[0, 1, 2, 3, 4], &spans, 3), Some(210));
    let area = Limits {
        base: 3,
        ceiling: 3,
        costs: &[80, 80, 80, 80, 80],
        ..two()
    };
    assert_eq!(area.floor(3, [5, 5, 5, 5, 5].into_iter()).bound(), 13);
    assert_eq!(area.floor(1, [5, 5, 5, 5, 5].into_iter()).bound(), 25);
}

#[test]
fn estimated_schedules_obey_both_caps_at_every_width() {
    let mut state = 16385u32;
    let mut draw = |limit: u32| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 10) % limit
    };
    let mut changed = 0;
    for _ in 0..192 {
        let n = 4 + draw(21) as usize;
        let times: Vec<_> = (0..n).map(|_| 15 + u64::from(draw(9)) * 10).collect();
        let costs: Vec<_> = (0..n).map(|_| 5 + u64::from(draw(15)) * 10).collect();
        let space = Limits {
            base: 2,
            ceiling: 4,
            costs: &costs,
            copies: 1,
            writers: (0..n).map(|_| draw(3) == 0).collect(),
            ..two()
        };
        let mut order: Vec<_> = (0..n).collect();
        order.sort_by_key(|&i| Reverse(times[i]));
        let original = order.clone();
        if space.improve(&mut order, &times).is_some() {
            changed += 1;
        }
        for width in 1..=4 {
            let time = space.finish_ms(&order, &times, width).unwrap();
            assert!(time >= space.floor(width, times.iter().copied()).bound());
            assert!(time <= space.finish_ms(&original, &times, width).unwrap());
        }
        order.sort_unstable();
        assert_eq!(order, (0..n).collect::<Vec<_>>());
    }
    assert!(changed > 0);
}

#[test]
fn memory_can_still_block_groups_when_every_group_has_a_cpu() {
    let space = Limits {
        base: 4,
        ceiling: 4,
        costs: &[40, 40, 120, 120],
        ..two()
    };
    let times = [100, 95, 85, 80];
    let choice = space.plan(4, |i| Some(times[i]), &[], 0).1;
    assert_eq!(
        choice,
        Priority::Constrained {
            original_ms: 260,
            chosen_ms: 195
        }
    );
}

#[test]
fn a_possible_extra_worker_can_reverse_the_forecast() {
    let fixed = Limits {
        costs: &[20, 20, 80, 20, 80],
        memory: 120,
        ..two()
    };
    let times = [100, 90, 80, 70, 60];
    let pick = |limits: &Limits<'_>| limits.plan(5, |i| Some(times[i]), &[], 0).1;
    assert_eq!(
        pick(&fixed),
        Priority::Constrained {
            original_ms: 230,
            chosen_ms: 210
        }
    );
    // A third slot takes 150 ms in the ordinary order and 160 ms in
    // the proposed order. Keep the existing priority on an elastic host.
    assert_eq!(
        pick(&Limits {
            ceiling: 3,
            ..fixed
        }),
        Priority::Longest
    );
}
