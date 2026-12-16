use super::*;
use crate::{command::Cost, run::ci::history::waiting_after};

#[test]
fn mixed_costs_follow_priority_and_return_memory_with_the_copy_slot() {
    // Writers 0 and 1 need the only copy slot. Group 2 needs too much
    // memory next to 0. Passing 2 must not discard its original priority.
    let mut q = Ready::new((0..5).collect(), &[], 0, 1, |i| i < 2);
    q.weigh(&[72, 16, 56, 24, 12], 96);
    let first = q.take(0).unwrap();
    assert_eq!(first.index, 0);
    assert!(
        q.claim(1, 80, |_| panic!("no group fits the live budget"))
            .is_none()
    );
    assert!(q.claim(1, 96, |_| false).is_none());
    let small = q.take(1).unwrap();
    assert_eq!(small.index, 3);
    assert!(q.take(2).is_none());
    assert_eq!(q.used_mib, 96);
    q.finish(first, false);
    let writer = q.take(1).unwrap();
    let large = q.take(2).unwrap();
    assert_eq!((writer.index, large.index), (1, 2));
    assert_eq!(q.used_mib, 96);
    assert!(q.take(3).is_none());
    for ticket in [small, writer, large] {
        q.finish(ticket, false)
    }
    let last = q.take(0).unwrap();
    assert_eq!(last.index, 4);
    q.finish(last, false);
    assert_eq!((q.len(), q.used_mib, q.peak_mib, q.slots), (0, 0, 96, 1));
}

#[test]
fn a_waiter_that_cannot_fit_never_funds_extra_cpu_work() {
    let mut q = Ready::new(vec![0, 1, 2, 3], &[1], 1, 0, |_| false);
    q.weigh(&[64, 72, 8, 8], 96);
    let first = q.take(0).unwrap();
    assert!(q.claim(1, 96, |pairs| pairs > 0).is_none());
    q.finish(first, false);
    let cpu = q.take(0).unwrap();
    let wait = q.claim(1, 96, |pairs| pairs == 1).unwrap();
    assert_eq!((cpu.index, wait.index), (2, 1));
    q.finish(wait, false);
    assert!(q.claim(1, 96, |pairs| pairs > 0).is_none());
    q.finish(cpu, false);
    let last = q.take(0).unwrap();
    assert_eq!(last.index, 3);
    q.finish(last, false);
    assert_eq!(q.used_mib, 0);
}

fn waiting(group_us: u128, command_ms: u128, cost: Cost) -> bool {
    waiting_after(group_us, command_ms, cost, || Some(0))
}

#[test]
fn quota_pauses_are_not_evidence_of_a_wait() {
    let cost = Cost {
        cpu_ms: Some(7),
        cpu_us: Some(7_000),
        blocked: true,
        ..Cost::default()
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
        ..Cost::default()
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
