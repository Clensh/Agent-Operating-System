use super::*;

#[test]
fn live_and_finished_steps_keep_worker_range_without_variable_names() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        run: dir.path().to_owned(),
        ..Paths::from_env()
    };
    let root = dir.path();
    std::fs::create_dir(root.join(".aos")).unwrap();
    let spec = serde_json::json!({"version":1,"steps":[{
        "id":"check","memory_mib":260,"argv":["true"],
        "worker_pool":{"max":4,"worker_mib":200,"env":[
            {"name":"PRIVATE_SERVER_WORKERS","max":3},
            {"name":"PRIVATE_UNIT_WORKERS","max":4,"worker_mib":40}
        ]}
    }]});
    std::fs::write(root.join(".aos/ci.json"), spec.to_string()).unwrap();
    let p = Pipeline::load(root, false).unwrap();
    let live = Progress::new(&paths, "id");
    let allocation = Allocation {
        threads: 4,
        memory_mib: 260,
        tasks: 4,
        pair_millicores: None,
        overlap_cpu_percent: None,
    };
    live.start(0, allocation);
    live.observe(&p, &[Value::Null]);
    let snapshot = serde_json::to_value(live.latest.borrow().as_ref().unwrap()).unwrap();
    let workers = p.recipes[0]
        .worker_pool
        .as_ref()
        .unwrap()
        .report(allocation);
    assert_eq!(
        workers["memory_limited_phases"],
        serde_json::json!(["PRIVATE_SERVER_WORKERS"])
    );
    let report = serde_json::json!({"steps":[{"id":"check","ok":true,"worker_pool":workers}]});
    let view = Progress::finished(&report).unwrap();
    for row in [&snapshot["steps"][0], &view[0]] {
        assert_eq!(row["workers"], 4);
        assert_eq!(row["min_workers"], 1);
        assert!(!row.to_string().contains("PRIVATE"));
    }
    assert!(crate::run::ci::summary(&report).contains("1–4 workers"));
}

#[test]
fn the_slowest_group_keeps_peak_memory_when_detailed_rows_are_removed() {
    let report = serde_json::json!({"steps":[{"id":"test","ok":true,"elapsed_ms":10,"suite":{
        "groups":2,"finished":2,"passed":2,"peak_group_mib":90,"lower_bound_us":7250,"execution_ms":8,
        "slowest":{"id":"compile","elapsed_us":6200,"cpu_us":5130,"peak_rss_kib":2049},
        "results":[{"id":"compile","stdout":"private"}]
    }}]});
    let view = Progress::finished(&report).unwrap();
    let suite = &view[0]["suite"];
    assert_eq!(suite["slowest"]["peak_rss_kib"], 2049);
    assert_eq!(suite["peak_group_mib"], 90);
    assert_eq!(suite["lower_bound_us"], 7250);
    assert!(crate::run::ci::summary(&report).contains("7 ms scheduling floor"));
    assert!(suite.get("results").is_none());
    assert!(crate::run::ci::summary(&report).contains("3 MiB peak RSS"));
}

#[test]
fn short_group_times_never_round_past_the_execution_interval() {
    for (us, display) in [(0, "0 µs"), (999, "999 µs"), (1000, "1 ms"), (2874, "2 ms")] {
        let report = serde_json::json!({"steps":[{"id":"test","ok":true,"elapsed_ms":3,"suite":{
            "groups":2,"execution_ms":2,"lower_bound_us":us,
            "slowest":{"id":"compile","elapsed_us":us}
        }}]});
        let text = crate::run::ci::summary(&report);
        assert!(
            text.contains(&format!("slowest compile {display}")),
            "{text}"
        );
        assert_eq!(text.contains("scheduling floor"), us >= 1000);
    }
}

#[test]
fn the_queue_distinguishes_a_measured_zero_from_an_ordinary_launch() {
    let launch = Allocation {
        threads: 1,
        tasks: 1,
        memory_mib: 128,
        pair_millicores: None,
        overlap_cpu_percent: Some(0),
    };
    let active = row("waiting", &Value::Null, Some((123, launch)));
    assert_eq!(active.state, "running");
    assert_eq!(active.overlap_cpu_percent, Some(0));
    let report = serde_json::json!({"steps":[
        {"id":"running","ok":true,"start_offset_us":12},
        {"id":"waiting","ok":false,"start_offset_us":35000,"overlap_cpu_percent":0,
         "stderr":"private"}
    ]});
    let view = Progress::finished(&report).unwrap();
    assert!(view[0].get("overlap_cpu_percent").is_none());
    assert_eq!(view[1]["overlap_cpu_percent"], 0);
    assert_eq!(view[1]["start_offset_us"], 35000);
    assert_eq!(view[1]["state"], "failed");
    assert!(view[1].get("stderr").is_none());
    let summary = crate::run::ci::summary(&report);
    assert_eq!(summary.matches("overlap at 0% CPU").count(), 1);
}

#[test]
fn the_live_reader_accepts_a_full_graph_with_group_failures() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        run: dir.path().to_owned(),
        ..Paths::from_env()
    };
    let group = "g".repeat(48);
    let step = serde_json::json!({"ok":false,"threads":1,"scratch":"system",
        "elapsed_ms":124,"start_offset_us":78234,
        "suite":{"groups":1,"finished":1,"passed":0,"first_failure":group,
        "first_difference":13,"stdout_checks":1,"execution_ms":88,"discovery_ms":0,"lower_bound_us":88221,
        "peak_group_mib":17,"fixture":{"setup_ms":8,"shared":true,"read_only":true},
        "slowest":{"id":group,"elapsed_us":88221,"cpu_us":38543,"peak_rss_kib":14477}}
    });
    let count = crate::run::ci::manifest::MAX_STEPS;
    let snapshot = Snapshot {
        id: "job".into(),
        log_revision: 1,
        steps: (0..count)
            .map(|i| row(&format!("step{i:044}"), &step, None))
            .collect(),
    };
    records::save(&paths.run, FILE, &snapshot).unwrap();
    let rows = read(&paths)
        .expect("a full supported graph must be visible")
        .steps;
    assert_eq!(rows.len(), count);
    assert_eq!(
        rows.last()
            .unwrap()
            .suite
            .as_ref()
            .unwrap()
            .first_failure
            .as_ref(),
        Some(&group)
    );
}

#[test]
fn the_queue_shows_junit_outcomes_and_the_slowest_pass_without_exposing_results() {
    let report = serde_json::json!({"steps":[{
        "id":"parser","ok":true,"reported_tests":3,
        "junit":{"passed":3,"skipped":2,"disabled":1,"listed":6,"timed":3,
            "case_us":170059,"slowest_us":99000, "inventory_sha256":"private"},
        "stdout":"private"
    }]});
    let view = Progress::finished(&report).unwrap();
    let text = view[0]["test_detail"].as_str().unwrap();
    assert_eq!(
        text,
        "3 passed · 2 skipped · 1 disabled · 99 ms slowest pass"
    );
    assert!(!view.to_string().contains("private"));
    assert!(crate::run::ci::summary(&report).contains(text));
}

#[test]
fn the_queue_distinguishes_failed_files_from_failed_cases_without_repeating_the_log() {
    let report = serde_json::json!({"steps":[{
        "id":"site","ok":false,"threads":2,
        "worker_pool":{"workers":2,"env":"APP_WORKERS"},
        "vitest_partial":super::super::report::Observed::default()
            .feed(" ✓ private.test.js (1 test) 32ms\n".as_bytes()).unwrap(),
        "vitest":{
            "files":{"passed":2,"failed":1,"skipped":0,"expected_fail":0,"todo":0,"total":3},
            "tests":{"passed":8,"failed":0,"skipped":1,"expected_fail":0,"todo":0,"total":9},
            "test_percent":83
        },
        "stderr":"private"
    }]});
    let view = Progress::finished(&report).unwrap();
    let text = view[0]["test_detail"].as_str().unwrap();
    for label in [
        "8 passed",
        "0 failed tests",
        "1 failed file",
        "1 skipped",
        "83%",
    ] {
        assert!(text.contains(label), "{text}");
    }
    assert_eq!(view[0]["workers"], 2);
    assert!(!view.to_string().contains("private"));
    assert!(crate::run::ci::summary(&report).contains(text));
}

#[test]
fn live_file_counts_survive_snapshots_without_exposing_test_names() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        run: dir.path().to_owned(),
        ..Paths::from_env()
    };
    let stream = Progress::new(&paths, "job");
    let allocation = Allocation {
        threads: 2,
        tasks: 2,
        memory_mib: 128,
        pair_millicores: None,
        overlap_cpu_percent: None,
    };
    let active = row("test", &Value::Null, Some((123, allocation)));
    let queued = row("other", &Value::Null, None);
    *stream.latest.borrow_mut() = Some(Snapshot {
        id: "job".into(),
        steps: vec![active, queued],
        log_revision: 1,
    });
    let counts = super::super::report::Observed::default()
        .feed(" ❯ private.test.js (1 test) 32ms\n".as_bytes())
        .unwrap();
    stream.files(0, counts);
    stream.files(1, counts);
    assert!(stream.changed.get());
    records::save(dir.path(), FILE, stream.latest.borrow().as_ref().unwrap()).unwrap();
    let state = read(&paths).unwrap();
    let detail = "partial · 1 file report · 1 test listed · 1 failed file · 0 failed tests";
    assert_eq!(state.steps[0].test_detail.as_deref(), Some(detail));
    assert!(state.steps[0].reported_tests.is_none());
    assert!(state.steps[1].test_detail.is_none());
    let interrupted = serde_json::json!({"steps":[{"id":"test","ok":false,"vitest_partial":counts,"stdout":"private"}]});
    let final_rows = Progress::finished(&interrupted).unwrap();
    assert_eq!(final_rows[0]["test_detail"], detail);
    assert!(super::super::summary(&interrupted).contains(detail));
    assert!(!final_rows.to_string().contains("private"));
}
