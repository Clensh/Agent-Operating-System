use super::{Limits, Priority, two};
use serde_json::json;
use std::time::Duration;

#[test]
fn keep_a_unique_partner_free_even_before_a_project_has_timings() {
    let limits = Limits {
        costs: &[40, 72, 88, 120],
        ..two()
    };
    let (mut schedule, choice) = limits.plan(4, |_| None, &[], 0);
    let first = schedule.claim(0, 160, |_| true).unwrap();
    let partner = schedule.claim(1, 160, |_| true).unwrap();
    assert_eq!((first.index, partner.index), (3, 0));
    assert_eq!(schedule.used_mib, 160);
    assert!(schedule.claim(2, 160, |_| true).is_none());
    schedule.finish(first, false);
    schedule.finish(partner, false);
    assert_eq!(schedule.len(), 2);

    let mut result = json!({"skipped":0});
    limits.report(&mut result, Duration::from_micros(20), &[10; 4], choice);
    let info = &result["schedule"];
    assert_eq!(info["order"], "conflict_waves");
    assert_eq!(info["prior_waves"], 3);
    assert_eq!(info["predicted_waves"], 2);
    assert!(info.get("predicted_ms").is_none());
    assert!(info.get("longest_first_ms").is_none());

    assert_eq!(
        limits.plan(4, |i| (i == 1).then_some(100), &[], 0).1,
        Priority::Longest
    );
    assert_eq!(limits.plan(4, |_| None, &[2], 2).1, Priority::Paired);
}

#[test]
fn keep_the_input_order_if_a_single_long_group_would_lose() {
    let limits = Limits {
        costs: &[40, 40, 72, 120],
        ..two()
    };
    let input = &[0, 1, 2, 3];
    let proposed = &[2, 3, 0, 1];
    let finish = |order: &[usize], times: &[u64]| limits.finish_ms(order, times, 2).unwrap();
    assert_eq!((finish(input, &[2; 4]), finish(proposed, &[2; 4])), (6, 4));
    let slow = &[2, 8, 2, 2];
    assert_eq!((finish(input, slow), finish(proposed, slow)), (8, 10));
    assert_eq!(limits.plan(4, |_| None, &[], 0).1, Priority::Longest);
}
