use super::*;
use serde_json::{Value, json};

fn mark(n: u8, ms: u32, total: u64, peak: u64) -> Value {
    json!({"ok":true,"reported_tests":8,"elapsed_ms":ms,
     "junit":{"inventory_sha256":"a".repeat(64),"passed":8,"timed":8,
              "case_us":total,"slowest_us":peak},
     "observed_wait":true,
     "worker_pool":{"workers":n,"measured_cpu_us":1_200_000,"spare_cpu":false,
       "learned_worker_millicores":500}})
}

#[test]
fn junit_shared_reader_waits_trigger_backoff_even_when_wall_time_improves() {
    let narrow = mark(1, 6107, 5_652_000, 720_000);
    let trial = Advice::observe(None, &narrow, 4).unwrap();
    // A pair saved 18% wall time, but the per-read timers rose by 59%.
    let wider = mark(2, 4987, 8_979_000, 1_298_000);
    let pause = Advice::observe(Some(trial), &wider, 4).unwrap();
    assert_eq!(pause.share(), None);
    let mut last = pause;
    for expected in [None, None, Some(500)] {
        last = Advice::observe(Some(last), &narrow, 4).unwrap();
        assert_eq!(last.share(), expected);
    }
}

#[test]
fn junit_limits_apply_to_proven_widths_but_tolerate_noise() {
    let narrow = mark(1, 6107, 5_600_000, 800_000);
    let trial = Advice::observe(None, &narrow, 4).unwrap();
    for retain in [false, true] {
        for (sum, peak, keep) in [
            (7_000_000, 1_200_000, true),
            (7_000_001, 1_200_000, false),
            (6_000_000, 1_200_001, false),
        ] {
            let mut x = mark(2, 3700, sum, peak);
            x["worker_pool"]["retain_only"] = retain.into();
            let saved = Advice::observe(Some(trial), &x, 4).unwrap();
            assert_eq!(saved.share(), keep.then_some(500));
            assert_eq!(saved.ceiling(), (keep && retain).then_some(2));
        }
    }
    let fast = Advice::observe(None, &mark(1, 6107, 1000, 250), 4).unwrap();
    assert_eq!(
        Advice::observe(Some(fast), &mark(2, 3700, 180_000, 80_000), 4)
            .unwrap()
            .share(),
        Some(500)
    );
}

#[test]
fn junit_partial_measurement_cannot_certify_a_wider_trial() {
    let single = mark(1, 6107, 5_600_000, 800_000);
    let trial = Advice::observe(None, &single, 4).unwrap();
    let mut unmeasured = mark(2, 3700, 3_000_000, 800_000);
    unmeasured["junit"]["timed"] = 7.into();
    assert!(Advice::observe(Some(trial), &unmeasured, 4).is_none());
    let mut invalid = mark(2, 3700, 5_600_000, 600_000);
    assert!(Advice::observe(Some(trial), &invalid, 4).is_none());
    invalid["junit"]["slowest_us"] = u64::MAX.into();
    assert!(Advice::observe(Some(trial), &invalid, 4).is_none());
}

#[test]
fn junit_evidence_can_justify_a_pair_while_preserving_the_quota_and_timing_checks() {
    // Whole-group readings from a half-core queue and timer run.
    fn report(n: u8, ms: u32, cpu: u64, total: u64, peak: u64) -> Value {
        let mut r = mark(n, ms, total, peak);
        r["reported_tests"] = 159.into();
        r["junit"]["timed"] = 159.into();
        r["junit"]["passed"] = 159.into();
        r["junit"]["p95_us"] = 475_000.into();
        let pool = &mut r["worker_pool"];
        pool["measured_cpu_us"] = cpu.into();
        pool["pair_millicores"] = 250.into();
        pool["timed_pair"] = true.into();
        if n == 1 {
            pool.as_object_mut()
                .unwrap()
                .remove("learned_worker_millicores");
        } else {
            pool["learned_worker_millicores"] = 250.into();
        }
        r
    }
    let narrow = report(1, 30_756, 4_873_126, 26_467_479, 2_503_550);
    let wide = report(2, 16_504, 4_802_266, 27_050_010, 2_505_298);
    let hint = Advice::observe(None, &narrow, 4).unwrap();
    assert_eq!((hint.share(), hint.ceiling()), (Some(250), Some(2)));
    let stored = serde_json::to_string(&(127, &hint)).unwrap();
    assert!(stored.len() <= 384);
    let restored: (usize, Advice) = serde_json::from_str(&stored).unwrap();
    assert!(restored.1.valid());
    assert_eq!(Advice::observe(Some(restored.1), &wide, 4), Some(hint));
    assert!(Advice::observe(None, &wide, 4).is_none());
    for x in [
        report(1, 30_756, 4_873_126, 26_467_479, 21_000_000),
        report(1, 30_756, 4_873_126, 15_000_000, 1_320_000),
        report(1, 30_756, 4_873_126, 57_000_000, 1_320_000),
        report(1, 30_756, 5_766_751, 26_467_479, 2_503_550),
    ] {
        assert!(Advice::observe(None, &x, 4).is_none());
    }
    let mut huge = narrow.clone();
    huge["junit"]["case_us"] = u64::MAX.into();
    assert!(Advice::observe(None, &huge, 4).is_none());
    let partial = {
        let mut r = narrow.clone();
        r["junit"]["timed"] = 150.into();
        r
    };
    assert!(Advice::observe(None, &partial, 4).is_none());
    let mut partial = wide.clone();
    partial["junit"]["timed"] = 151.into();
    assert!(Advice::observe(Some(hint), &partial, 4).is_none());
    let slower = report(2, 23_200, 4_802_266, 27_050_010, 2_505_298);
    assert_eq!(
        Advice::observe(Some(hint), &slower, 4).unwrap().share(),
        None
    );
    let one_slow = report(2, 16_504, 4_802_266, 27_050_010, 4_505_298);
    assert_eq!(
        Advice::observe(Some(hint), &one_slow, 4).unwrap().share(),
        None
    );
}

#[test]
fn junit_checks_tail_latency_even_with_a_steady_peak_and_lower_sum() {
    fn distribution(workers: u8, n: u64, p95: u64) -> Value {
        let mut r = if workers == 1 {
            mark(1, 9600, 3_900_000, 1_000_000)
        } else {
            mark(2, 5900, 3_800_000, 1_000_000)
        };
        r["reported_tests"] = n.into();
        r["junit"]["timed"] = n.into();
        r["junit"]["passed"] = n.into();
        r["junit"]["p95_us"] = p95.into();
        r
    }
    for (count, base, tail, accept) in [
        (100, 50_000, 75_000, true),
        (100, 50_000, 75_001, false),
        (100, 20_000, 44_999, true),
        (100, 20_000, 45_000, false),
        (99, 50_000, 90_000, true),
    ] {
        let first = Advice::observe(None, &distribution(1, count, base), 4).unwrap();
        let second = Advice::observe(Some(first), &distribution(2, count, tail), 4).unwrap();
        assert_eq!(second.share(), accept.then_some(500));
    }
    // Six observed values including the maximum cannot fit the total.
    assert!(Advice::observe(None, &distribution(1, 100, 780_000), 4).is_none());
    assert!(Advice::observe(None, &distribution(1, 100, u64::MAX), 4).is_none());
}
