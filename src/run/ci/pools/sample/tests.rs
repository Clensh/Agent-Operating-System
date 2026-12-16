use super::*;

#[test]
fn retaining_a_measured_pair_is_not_a_request_to_double_it_again() {
    let signal = Cost {
        cpu_us: Some(2_620_000),
        blocked: true,
        ..Cost::default()
    };
    let measure = |workers, used| {
        pool_wait(
            14_300,
            workers,
            signal,
            Some(250),
            &serde_json::Value::Null,
            || {
                Some(CommandCpu {
                    used,
                    lost: 5_860_000,
                    stalled: 1_040_000,
                })
            },
        )
    };
    // 4.22 CPU seconds remain after charging the full throttle time.
    // Never start from this usage with one worker. Two are at their cap.
    assert!(measure(1, 2_620_000).is_none());
    assert!(measure(2, 2_620_000).is_some());
    assert!(measure(2, 3_165_000).is_some());
    assert!(measure(2, 3_165_001).is_none());
}

#[test]
fn a_small_pool_pays_for_all_lost_quota_before_it_can_split() {
    let signal = Cost {
        cpu_us: Some(50_000),
        blocked: true,
        ..Cost::default()
    };
    let measure = |workers, used, lost, stalled| {
        pool_wait(
            2000,
            workers,
            signal,
            Some(250),
            &serde_json::Value::Null,
            || {
                Some(CommandCpu {
                    used,
                    lost,
                    stalled,
                })
            },
        )
    };
    // One second remains after the quota stall. Under half a CPU
    // a single worker can spend at most 150 ms in that remaining time.
    let first = measure(1, 150_000, 1_000_000, 200_000).unwrap();
    assert!(!first.retain_only && !first.spare);
    assert!(measure(1, 150_001, 1_000_000, 200_000).is_none());
    assert!(measure(2, 300_000, 1_000_000, 200_000).is_some());
    assert!(measure(2, 375_001, 1_000_000, 200_000).is_none());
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
        pool_wait(2000, 2, signal, None, &serde_json::Value::Null, || {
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
        pool_wait(2000, 2, signal, None, &serde_json::Value::Null, || {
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
        pool_wait(ms, workers, cost, None, &serde_json::Value::Null, || {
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

#[test]
fn timed_pair_requires_measured_cases_and_bounded_contention() {
    let signal = Cost {
        cpu_us: Some(4_600_000),
        blocked: true,
        ..Cost::default()
    };
    let cases = serde_json::json!({"reported_tests":159,"junit":{
        "timed":159,"passed":159,"p95_us":475_000,"case_us":26_467_479,"slowest_us":2_503_550}});
    let trial = |workers, used, lost, stalled, details: &serde_json::Value| {
        let ms = if workers == 1 { 30756 } else { 16504 };
        pool_wait(ms, workers, signal, Some(250), details, || {
            Some(CommandCpu {
                used,
                lost,
                stalled,
            })
        })
    };
    let single = |record| trial(1, 4_873_126, 5_643_364, 4_071_663, record);
    let hint = single(&cases).unwrap();
    assert!(hint.timed_pair && !hint.retain_only && !hint.spare);
    assert!(single(&serde_json::Value::Null).is_none());
    let mut bad = cases.clone();
    bad["junit"]["timed"] = 158.into();
    assert!(single(&bad).is_none());
    let wide = trial(2, 4_802_266, 6_802_459, 4_328_451, &cases).unwrap();
    assert!(wide.timed_pair && !wide.spare);
    // Either upper bound independently prevents a trial or its retention.
    for (n, used, delay, stalls) in [
        (1, 5_766_750, 7_689_000, 6_151_200),
        (2, 6_189_000, 8_252_000, 4_951_200),
    ] {
        assert!(trial(n, used, delay, stalls, &cases).is_some());
        assert!(trial(n, used + 1, delay, stalls, &cases).is_none());
        assert!(trial(n, used, delay + 1, stalls, &cases).is_none());
        assert!(trial(n, used, delay, stalls + 1, &cases).is_none());
    }
    assert!(trial(3, 4_802_266, 6_802_459, 4_328_451, &cases).is_none());
}
