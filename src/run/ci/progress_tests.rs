use super::*;

#[test]
fn the_slowest_group_keeps_peak_memory_when_detailed_rows_are_removed() {
    let report = serde_json::json!({"steps":[{"id":"test","ok":true,"elapsed_ms":10,"suite":{
        "groups":2,"finished":2,"passed":2,"peak_group_mib":90,
        "slowest":{"id":"compile","elapsed_us":6200,"cpu_us":5130,"peak_rss_kib":2049},
        "results":[{"id":"compile","stdout":"private"}]
    }}]});
    let view = Progress::finished(&report).unwrap();
    let suite = &view[0]["suite"];
    assert_eq!(suite["slowest"]["peak_rss_kib"], 2049);
    assert_eq!(suite["peak_group_mib"], 90);
    assert!(suite.get("results").is_none());
    assert!(crate::run::ci::summary(&report).contains("3 MiB peak RSS"));
}

#[test]
fn the_queue_distinguishes_a_measured_zero_from_an_ordinary_launch() {
    let launch = Allocation {
        threads: 1,
        memory_mib: 128,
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
        "first_difference":13,"stdout_checks":1,"execution_ms":88,"discovery_ms":0,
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
fn the_queue_distinguishes_failed_files_from_failed_cases_without_repeating_the_log() {
    let report = serde_json::json!({"steps":[{
        "id":"site","ok":false,"threads":2,
        "worker_pool":{"workers":2,"env":"APP_WORKERS"},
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
