use super::*;

fn reading(n: u8, elapsed: u32, cpu: u64) -> Reading {
    Reading {
        inventory: None,
        times: None,
        workers: n,
        ms: elapsed,
        cpu_us: cpu * 1000,
        reported: Some(412),
        pair_millicores: None,
    }
}

fn capacity(cpu_millicores: usize) -> crate::system::Budget {
    crate::system::Budget {
        cpu_millicores,
        subcore_gap_us: Some(50_000),
        ..crate::system::Budget::local()
    }
}

fn first() -> Reading {
    reading(1, 12000, 860)
}

fn next(hint: Option<Advice>, reading: Reading, spare: bool) -> Advice {
    Advice::after(hint, reading, spare, 8)
}

#[test]
fn the_smallest_share_needs_proof_that_wider_execution_helped() {
    let a = next(None, first(), true);
    assert_eq!(a.share(), Some(500));
    assert!(a.compatible(|| panic!("ordinary advice must not resample capacity")));
    let wide = reading(2, 6850, 960);
    for trial in [
        next(Some(a), reading(1, 5550, 560), true),
        next(Some(a), wide, false),
        next(Some(a), reading(2, 9600, 980), true),
        next(Some(a), reading(2, 7100, 1100), true),
        Advice::after(Some(a), wide, true, 2),
    ] {
        assert_eq!(trial.share(), Some(500));
    }
    let b = next(Some(a), wide, true);
    assert_eq!(b.share(), Some(250));
    assert!(!b.compatible(|| capacity(750)));
    assert!(!b.compatible(|| capacity(250)));
    assert!(b.compatible(|| capacity(1000)));
    // Keep measuring against two workers so gradual regressions count.
    let c = next(Some(b), reading(4, 4200, 990), true);
    let d = next(Some(c), reading(4, 5350, 1150), true);
    assert_eq!(d, b);
    assert_eq!(
        next(Some(d), reading(4, 6490, 1150), true).share(),
        Some(500)
    );
}

#[test]
fn extra_workers_that_waste_time_or_cpu_back_off_without_flapping() {
    let a = next(None, first(), true);
    for waste in [reading(2, 12010, 880), reading(2, 8910, 1550)] {
        let mut b = next(Some(a), waste, true);
        let mut ordinary = 0;
        for _ in 0..8 {
            if b.share().is_some() {
                break;
            }
            ordinary += 1;
            b = next(Some(b), first(), true);
        }
        assert_eq!(ordinary, 3);
        assert_eq!(b.share(), Some(500));
    }
    let b = next(Some(a), reading(2, 6500, 965), true);
    let c = next(Some(b), reading(4, 4800, 1070), false);
    assert_eq!(c.share(), Some(500));
    assert_eq!(
        next(Some(c), reading(2, 6600, 930), true).share(),
        Some(500)
    );
}

#[test]
fn changes_in_reported_work_or_available_slots_restart_the_comparison() {
    let a = next(None, first(), true);
    for reported in [None, Some(99), Some(413)] {
        let different = Reading {
            reported,
            ..reading(2, 3000, 500)
        };
        assert_eq!(next(Some(a), different, true), next(None, different, true));
    }
    let b = next(Some(a), reading(2, 6150, 960), true);
    assert_eq!(b.share(), Some(250));
    for n in 1..=2 {
        let restricted = reading(n, 8300, 550);
        assert_eq!(
            next(Some(b), restricted, true),
            next(None, restricted, true)
        );
    }
}

#[test]
fn no_sample_without_a_complete_clean_observation() {
    let result = serde_json::json!({"ok":true,"elapsed_ms":5000,"observed_wait":true,
         "worker_pool":{"workers":2,"measured_cpu_us":650_000,"spare_cpu":true}});
    let trial = Advice::observe(None, &result, 8).unwrap();
    assert_eq!(trial.share(), Some(500));
    for field in [
        "/ok",
        "/elapsed_ms",
        "/observed_wait",
        "/worker_pool/workers",
        "/worker_pool/measured_cpu_us",
        "/worker_pool/spare_cpu",
    ] {
        let mut bad = result.clone();
        *bad.pointer_mut(field).unwrap() = serde_json::Value::Null;
        assert_eq!(Advice::observe(Some(trial), &bad, 8), None);
    }
    for workers in [0, 65, 257] {
        let mut bad = result.clone();
        bad["worker_pool"]["workers"] = serde_json::json!(workers);
        assert!(Advice::observe(None, &bad, 8).is_none());
    }
}

#[test]
fn mixed_cpu_and_wait_can_expand_once_but_keep_the_same_cpu_ceiling() {
    // At 30% per worker a doubling projects at most 60% of one CPU.
    let mut result = serde_json::json!({"ok":true,"elapsed_ms":5000,"observed_wait":true,
         "worker_pool":{"workers":1,"measured_cpu_us":1_500_000,"spare_cpu":false}});
    let trial = Advice::observe(None, &result, 8).unwrap();
    assert_eq!(trial.share(), Some(500));
    result["worker_pool"]["measured_cpu_us"] = 1_500_001.into();
    assert_eq!(Advice::observe(None, &result, 8), None);
    result["worker_pool"]["workers"] = 2.into();
    result["elapsed_ms"] = 2900.into();
    assert_eq!(Advice::observe(Some(trial), &result, 8), Some(trial));
}

fn pressed(ms: u64) -> serde_json::Value {
    serde_json::json!({"ok":true,"elapsed_ms":ms,"observed_wait":true,"reported_tests":412,
        "worker_pool":{"workers":2,"measured_cpu_us":1_075_000,"spare_cpu":true,
            "learned_worker_millicores":500,"retain_only":true}})
}

#[test]
fn bursts_can_only_keep_the_width_that_proved_itself() {
    let a = next(None, first(), true);
    let sample = pressed(9000);
    // Even when a normal trial could qualify for four workers, there is
    // no permission to increase while another runnable task has to wait.
    let b = Advice::observe(Some(a), &sample, 8).unwrap();
    assert_eq!(b.share(), Some(500));
    assert_eq!(serde_json::to_value(b).unwrap()["ceiling"], 2);
    assert_eq!(Advice::observe(Some(b), &sample, 8), Some(b));
    let mut ordinary = sample.clone();
    ordinary["worker_pool"]["retain_only"] = false.into();
    assert_eq!(
        Advice::observe(Some(b), &ordinary, 8).unwrap().share(),
        Some(250)
    );
}

#[test]
fn time_saved_under_pressure_needs_unchanged_work_and_bounded_cpu() {
    let prior = Some(next(None, first(), true));
    let sample = pressed(9000);
    assert!(Advice::observe(None, &sample, 8).is_none());
    assert!(Advice::observe(prior, &pressed(9001), 8).is_none());
    assert!(Advice::observe(prior, &sample, 1).is_none());
    for (field, value) in [
        ("/worker_pool/learned_worker_millicores", 250),
        ("/worker_pool/workers", 1),
        ("/worker_pool/measured_cpu_us", 1_075_001),
        ("/reported_tests", 411),
    ] {
        let mut bad = sample.clone();
        *bad.pointer_mut(field).unwrap() = value.into();
        assert!(Advice::observe(prior, &bad, 8).is_none(), "{field}");
    }
    let mut absent = sample;
    absent["reported_tests"] = serde_json::Value::Null;
    let mut anchor = first();
    anchor.reported = None;
    assert!(Advice::observe(Some(next(None, anchor, true)), &absent, 8).is_none());
}

#[test]
fn the_smallest_share_rejects_an_unsupported_cpu_margin() {
    let a = next(None, first(), true);
    let mut observation = pressed(9000);
    observation["worker_pool"]["retain_only"] = false.into();
    observation["worker_pool"]["measured_cpu_us"] = 1_800_001.into();
    assert!(Advice::observe(None, &observation, 8).is_none());
    let mut saved = next(Some(a), reading(2, 6850, 960), true);
    assert_eq!(saved.share(), Some(250));
    saved.anchor.cpu_us = 1_370_000;
    assert!(saved.valid());
    saved.anchor.cpu_us += 1;
    assert!(!saved.valid());
}

fn subcore(workers: u8, pair: u16, ms: u64, cpu: u64) -> serde_json::Value {
    serde_json::json!({"ok":true,"elapsed_ms":ms,"observed_wait":true,
        "worker_pool":{"workers":workers,"measured_cpu_us":cpu,"spare_cpu":false,
          "pair_millicores":pair, "learned_worker_millicores":(workers==2).then_some(pair)}})
}

#[test]
fn a_pair_shares_one_small_quota_and_never_grants_a_third_slot() {
    for pair in [250, 375, 499] {
        let single = subcore(1, pair, 26_000, 2_340_000);
        let wide = subcore(2, pair, 14_000, 2_235_000);
        let hint = Advice::observe(None, &single, 8).unwrap();
        assert_eq!(hint.share(), Some(usize::from(pair)));
        assert_eq!(hint.ceiling(), Some(2));
        assert!(hint.compatible(|| capacity(usize::from(pair) * 2)));
        assert!(!hint.compatible(|| capacity(1000)));
        assert!(!hint.compatible(|| capacity(usize::from(pair) * 2 - 1)));
        assert_eq!(Advice::observe(Some(hint), &wide, 8), Some(hint));
        assert!(Advice::observe(None, &wide, 8).is_none());
        assert!(Advice::observe(Some(hint), &wide, 1).is_none());
        let mut changed = wide.clone();
        changed["reported_tests"] = 164.into();
        assert!(Advice::observe(Some(hint), &changed, 8).is_none());
        changed = wide.clone();
        changed["worker_pool"]["learned_worker_millicores"] = 500.into();
        assert!(Advice::observe(Some(hint), &changed, 8).is_none());
        for slower in [
            subcore(2, pair, 19_501, 2_180_000),
            subcore(2, pair, 14_000, 2_925_001),
        ] {
            let pause = Advice::observe(Some(hint), &slower, 8).unwrap();
            assert!(pause.share().is_none());
            let mut last = pause;
            for expected in [None, None, hint.share()] {
                last = Advice::observe(Some(last), &single, 8).unwrap();
                assert_eq!(last.share(), expected);
            }
        }
        let full = serde_json::json!({"ok":true,"elapsed_ms":24_000,"observed_wait":true,
            "worker_pool":{"workers":1,"measured_cpu_us":2_180_000,"spare_cpu":true}});
        assert_eq!(
            Advice::observe(Some(hint), &full, 8),
            Advice::observe(None, &full, 8)
        );
    }
}

#[test]
fn small_quota_evidence_requires_a_real_budget_and_enough_idle_time() {
    for bad in [
        subcore(1, 0, 5000, 10_000),
        subcore(1, 249, 5000, 10_000),
        subcore(1, 500, 5000, 10_000),
        subcore(1, 250, 5000, 750_001),
        subcore(3, 300, 5000, 90_000),
    ] {
        assert!(Advice::observe(None, &bad, 8).is_none());
    }
    let first = Advice::observe(None, &subcore(1, 250, 5000, 750_000), 8).unwrap();
    // A genuinely faster pair may keep its two slots. It cannot turn
    // this reading into a new anchor or exceed the separate CPU ceiling.
    let pair = subcore(2, 250, 2200, 810_000);
    assert_eq!(Advice::observe(Some(first), &pair, 8), Some(first));
    assert!(Advice::observe(None, &pair, 8).is_none());
    assert!(Advice::observe(Some(first), &subcore(2, 250, 2200, 825_001), 8).is_none());
}

#[test]
fn equal_counts_with_different_junit_inventories_do_not_preserve_a_wider_pool() {
    let single = serde_json::json!({"ok":true,"reported_tests":159,"elapsed_ms":24_132,
        "junit":{"inventory_sha256":"a".repeat(64)},"observed_wait":true,
        "worker_pool":{"workers":1,"measured_cpu_us":1_940_000,"spare_cpu":true}});
    let trial = Advice::observe(None, &single, 4).unwrap();
    let pair = serde_json::json!({"ok":true,"reported_tests":159,"elapsed_ms":12_219,
        "junit":{"inventory_sha256":"a".repeat(64)},"observed_wait":true,
        "worker_pool":{"workers":2,"measured_cpu_us":1_920_000,"spare_cpu":true,
            "learned_worker_millicores":500}});
    let wide = Advice::observe(Some(trial), &pair, 4).unwrap();
    assert_eq!(wide.share(), Some(250));
    let mut observation = serde_json::json!({"ok":true,"reported_tests":159,"elapsed_ms":8353,
        "junit":{"inventory_sha256":"a".repeat(64)},"observed_wait":true,
        "worker_pool":{"workers":4,"measured_cpu_us":1_974_000,"spare_cpu":true,
            "learned_worker_millicores":250,"retain_only":true}});
    let held = Advice::observe(Some(wide), &observation, 4).unwrap();
    assert_eq!(held.ceiling(), Some(4));
    let stored = serde_json::to_string(&(127, &held)).unwrap();
    assert!(stored.len() <= 256);
    let restored: (usize, Advice) = serde_json::from_str(&stored).unwrap();
    assert_eq!(restored.1, held);
    for other in ["b".repeat(64), "invalid".to_owned()] {
        observation["junit"]["inventory_sha256"] = other.into();
        assert!(Advice::observe(Some(wide), &observation, 4).is_none());
    }
    observation.as_object_mut().unwrap().remove("junit");
    assert!(Advice::observe(Some(held), &observation, 4).is_none());
}
