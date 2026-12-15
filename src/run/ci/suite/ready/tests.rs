use super::*;

fn waiting(group_us: u128, command_ms: u128, cost: Cost) -> bool {
    waiting_after(group_us, command_ms, cost, || Some(0))
}

#[test]
fn quota_pauses_are_not_evidence_of_a_wait() {
    let cost = Cost {
        cpu_ms: Some(7),
        cpu_us: Some(7_000),
        blocked: true,
    };
    assert!(waiting_after(82_100, 82, cost, || Some(47_000)));
    assert!(!waiting_after(82_100, 82, cost, || Some(75_000)));
    assert!(!waiting_after(82_100, 82, cost, || None));
    assert!(waiting_after(995_000, 995, cost, || Some(75_000)));
    assert!(!waiting_after(7_200, 7, cost, || panic!(
        "CPU-bound group need not resample"
    )));
}

#[test]
fn short_predictions_need_precise_blocking_time_inside_the_command() {
    let cost = Cost {
        cpu_ms: Some(1),
        cpu_us: Some(1600),
        blocked: true,
    };
    assert!(waiting(8_500, 8, cost));
    assert!(!waiting(7_999, 7, cost));
    assert!(!waiting(
        8_500,
        8,
        Cost {
            cpu_us: Some(1601),
            ..cost
        }
    ));
    assert!(!waiting(
        8_500,
        8,
        Cost {
            cpu_us: Some(0),
            ..cost
        }
    ));
    assert!(!waiting(
        8_500,
        8,
        Cost {
            blocked: false,
            ..cost
        }
    ));
    // A fast process after a slow input copy should not count as a wait.
    assert!(!waiting(120_000, 8, cost));
    assert!(!waiting(
        90_000,
        90,
        Cost {
            cpu_us: None,
            ..cost
        }
    ));
}

#[test]
fn retiring_a_wrong_prediction_restores_longest_first_order() {
    let mut ready = Ready::new(vec![4, 3, 5, 1, 0, 2], &[0, 2, 4], 1, 1, |i| {
        i == 3 || i == 5
    });
    let busy = ready.take(0).unwrap();
    let wake = ready.take(1).unwrap();
    assert_eq!((busy.index, wake.index), (3, 4));
    ready.finish(wake, false);
    assert_eq!(ready.pairs(1), 0);
    // Group 5 needs the only copy slot so group 1 should go next.
    let next = ready.take(1).unwrap();
    assert_eq!(next.index, 1);
    ready.finish(busy, false);
    assert_eq!(ready.take(1).unwrap().index, 5);
}

#[test]
fn one_copy_slot_can_move_between_classes_without_blocking_readers() {
    // Index 0, 1 and 2 need a private file. Only 0 and 4 predict a wait.
    let mut ready = Ready::new(vec![1, 0, 2, 4, 3], &[0, 4], 1, 1, |i| i < 3);
    let writer = ready.take(0).unwrap();
    assert!(writer.index == 1 && writer.copy && !writer.predicted_wait);
    assert_eq!(ready.eligible(), 2);
    let reader = ready.take(1).unwrap();
    assert!(reader.index == 4 && !reader.copy && reader.predicted_wait);
    let other = ready.take(2).unwrap();
    assert!(other.index == 3 && !other.copy && !other.predicted_wait);
    assert_eq!(ready.eligible(), 0);
    assert!(ready.take(3).is_none());
    ready.finish(reader, true);
    assert_eq!(ready.pairs(2), 0);
    assert_eq!(ready.eligible(), 0);
    ready.finish(writer, false);
    assert_eq!(ready.eligible(), 1);
    let slow = ready.take(1).unwrap();
    assert!(slow.index == 0 && slow.copy && slow.predicted_wait);
    assert_eq!(ready.eligible(), 0);
    ready.finish(slow, false);
    let last = ready.take(1).unwrap();
    assert!(last.index == 2 && last.copy);
    ready.finish(other, false);
    ready.finish(last, false);
    assert_eq!(ready.slots, 1);
    assert_eq!(ready.len(), 0);
}

#[test]
fn lend_only_to_distinct_complementary_groups_and_revoke_stale_hints() {
    let mut ready = Ready::new(vec![2, 0, 3, 1, 4], &[0, 3], 2, 0, |_| false);
    assert_eq!(ready.pairs(0), 2);
    let busy = ready.take(0).unwrap();
    assert!(busy.index == 2 && !busy.predicted_wait);
    let ticket = ready.take(1).unwrap();
    assert!(ticket.index == 1 && !ticket.predicted_wait);
    let wait = ready.take(2).unwrap();
    assert!(wait.index == 0 && wait.predicted_wait);
    ready.finish(busy, false);
    let ticket = ready.take(2).unwrap();
    assert!(ticket.index == 4 && !ticket.predicted_wait);
    ready.finish(wait, false);
    assert_eq!(ready.pairs(2), 0);
    let ticket = ready.take(2).unwrap();
    assert!(ticket.index == 3 && ticket.predicted_wait);
    assert_eq!(ready.len(), 0);
    for (wall, cpu) in [(0, Some(0)), (99, Some(0)), (100, None), (120, Some(25))] {
        assert!(!waiting(
            wall * 1000,
            wall,
            Cost {
                cpu_ms: cpu,
                ..Cost::default()
            }
        ));
    }
    assert!(waiting(
        100_000,
        100,
        Cost {
            cpu_ms: Some(20),
            ..Cost::default()
        }
    ));
}

#[test]
fn known_waiters_can_overlap_each_other_without_spending_an_extra_copy() {
    let q = |slots| Ready::new(vec![2, 0, 1], &[0, 1, 2], 1, slots, |_| true);
    assert_eq!(q(1).pairs(0), 0);
    let mut ready = q(2);
    assert_eq!(ready.pairs(0), 1);
    let first = ready.take(0).unwrap();
    let other = ready.take(1).unwrap();
    assert_eq!((first.index, other.index, ready.paired), (2, 0, 1));
    assert_eq!(ready.eligible(), 0);
    ready.finish(first, false);
    assert_eq!(ready.pairs(1), 0);
    assert_eq!(ready.eligible(), 1);
    ready.finish(other, true);
    assert_eq!(ready.take(0).unwrap().index, 1);
}

#[test]
fn a_wait_phase_excludes_every_unknown_or_blocked_group_and_revokes_on_change() {
    // Writers 1 and 2 have only one scratch slot between them.
    let mut groups = Ready::new(vec![1, 0, 2, 3], &[0, 3], 1, 1, |i| i == 1 || i == 2);
    assert!(!groups.only_waits(0));
    let writer = groups.take(0).unwrap();
    let wait = groups.take(1).unwrap();
    assert_eq!((writer.index, wait.index), (1, 0));
    assert!(!groups.only_waits(2));
    groups.finish(writer, false);
    assert!(!groups.only_waits(1));
    let next = groups.take(1).unwrap();
    assert_eq!(next.index, 2);
    assert!(!groups.only_waits(2));
    groups.finish(next, false);
    assert!(groups.only_waits(1));
    groups.finish(wait, false);
    assert!(!groups.only_waits(0));
}

#[test]
fn a_single_class_or_fixed_pool_preserves_the_original_order() {
    for (indices, width) in [(vec![0, 1], 2), (vec![1], 0), (vec![], 3)] {
        let mut queue = Ready::new(vec![1, 0], &indices, width, 0, |_| false);
        assert_eq!(queue.pairs(0), 0);
        let ticket = queue.take(0).unwrap();
        assert!(ticket.index == 1 && !ticket.predicted_wait);
        let ticket = queue.take(1).unwrap();
        assert!(ticket.index == 0 && !ticket.predicted_wait);
    }
}
