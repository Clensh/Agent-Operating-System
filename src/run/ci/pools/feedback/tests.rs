use super::*;

fn reading(n: u8, elapsed: u32, cpu: u64) -> Reading {
    Reading {
        workers: n,
        ms: elapsed,
        cpu_us: cpu * 1000,
        reported: Some(412),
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
