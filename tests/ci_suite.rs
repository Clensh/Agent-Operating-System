#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::json;
use std::{fs, path::Path};

#[test]
fn suite_caps_nested_compute_pools_for_each_command() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Discovery and test execution each pass through a different launcher.
    let proof = r#"test "$AOS_THREADS:$OMP_NUM_THREADS:$MKL_NUM_THREADS:$OPENBLAS_NUM_THREADS:$BLIS_NUM_THREADS:$NUMEXPR_NUM_THREADS:$POLARS_MAX_THREADS" = 1:1:1:1:1:1:1"#;
    let group = json!([{"id":"vectors","argv":["sh","-ec",proof]}]);
    fs::write(root.join("cases"), group.to_string()).unwrap();
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"numeric","memory_mib":64,"threads":1,
            "suite":{"case_memory_mib":32,"discover":["sh","-ec",format!("{proof} && cat cases")]}
        }]}),
    );
    let run = invoke(root, &["run", "--fresh"], true);
    assert_eq!(run["steps"][0]["suite"]["passed"], 1);
}

#[test]
fn discovered_costs_are_checked_before_starting_any_group() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"mix","memory_mib":56,"threads":1,"scratch_mib":8,
            "suite":{"case_memory_mib":32,"discover":["cat","list"]}
        }]}),
    );
    let list = |cost: serde_json::Value| {
        let cases = json!([
            {"id":"first","argv":["touch","ran"]},
            {"id":"last","argv":["true"],"memory_mib":cost}
        ]);
        fs::write(root.join("list"), cases.to_string()).unwrap();
    };
    for bad in [json!(0), json!(null), json!(49), json!(u64::MAX)] {
        list(bad);
        let run = invoke(root, &["run"], false);
        assert_eq!(run["steps"][0]["ok"], false);
        assert!(!root.join("ran").exists());
    }
    list(json!(48));
    let run = invoke(root, &["run"], true);
    let suite = &run["steps"][0]["suite"];
    assert_eq!(suite["passed"], 2);
    assert_eq!(suite["peak_group_mib"], 48);
    assert_eq!(suite["results"][0]["memory_mib"], 32);
    assert_eq!(suite["results"][1]["memory_mib"], 48);
    assert!(root.join("ran").exists());
}

#[test]
fn mixed_groups_report_their_costs_and_preserve_every_outcome() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // An explicit pool keeps the declared step budget even on a large host.
    let mut config = json!({"version":1,"steps":[{
    "id":"mix","memory_mib":64,"threads":1,"suite":{"case_memory_mib":48,"cases":[
        {"id":"large","argv":["true"]},
        {"id":"smaller","memory_mib":16,"argv":["sh","-c","exit 5"]},
        {"id":"last","memory_mib":16,"argv":["touch","done"]}
    ]}}]});
    write(root, config.clone());
    let plan = invoke(root, &["plan"], true);
    let limits = &plan["steps"][0]["suite"]["group_memory_mib"];
    assert_eq!(limits["min"], 16);
    assert_eq!(limits["max"], 48);
    let run = invoke(root, &["run"], false);
    let suite = &run["steps"][0]["suite"];
    assert_eq!(suite["passed"], 2);
    assert_eq!(suite["first_failure"], "smaller");
    assert_eq!(suite["peak_group_mib"], 48);
    assert!(root.join("done").exists());
    config["steps"][0]["suite"]["cases"][1]["memory_mib"] = json!(65);
    write(root, config);
    invoke(root, &["plan"], false);
}

#[test]
fn discovery_never_runs_at_preview_and_bad_lists_start_no_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = json!({"version":1,"steps":[{"id":"test","suite":{
        "case_memory_mib":8,"discover":["sh","-c","touch found;cat list"]
    }}]});
    write(root, config);
    let preview = invoke(root, &["plan"], true);
    assert_eq!(preview["steps"][0]["suite"]["dynamic"], true);
    assert!(!root.join("found").exists());
    let first = json!({"id":"first","argv":["touch","leak"]});
    for list in [
        json!([]),
        json!([first, first]),
        json!([first,{"id":"last","argv":[]}]),
        json!([first,{"id":"last","argv":["true"],"timeout_ms":0}]),
        json!([first,{"id":"last","argv":["true"],"typo":1}]),
    ] {
        fs::write(root.join("list"), list.to_string()).unwrap();
        let data = invoke(root, &["run"], false);
        assert!(root.join("found").exists());
        assert_eq!(data["steps"][0]["ok"], false);
    }
    // A valid prefix plus oversize whitespace must not execute that prefix.
    let mut list = json!([first]).to_string().into_bytes();
    list.resize(1024 * 1024 + 1, b' ');
    fs::write(root.join("list"), list).unwrap();
    let data = invoke(root, &["run"], false);
    assert!(
        data["steps"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("1 MiB")
    );
    assert!(!root.join("leak").exists());
}

#[test]
fn suite_keeps_real_arguments_outcomes_and_private_workspaces_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = json!({"version":1,"parallelism":1,"steps":[
        {"id":"test","scratch_mib":8,"suite":{"case_memory_mib":16,"cases":[
            {"id":"short","argv":["sh","-c","echo short >> ran; echo \"$TMPDIR\" >> dirs; printf '%s' \"$1\"","check","$(touch wrong)"],"estimate_ms":1},
            {"id":"long","argv":["sh","-c","echo long >> ran; echo \"$TMPDIR\" >> dirs; echo '# pass 11'"],"report":"tap","estimate_ms":500},
            {"id":"timeout","argv":["sleep","5"],"timeout_ms":25,"estimate_ms":10},
            {"id":"missing","argv":["true"],"report":"unittest","estimate_ms":5},
            {"id":"failure","argv":["sh","-c","echo failure >&2;exit 8"],"estimate_ms":2}
        ]}},
        {"id":"next","after":["test"],"argv":["touch","wrong"]}]});
    write(root, config);
    let v = invoke(root, &["run"], false);
    let job = &v["steps"][0];
    assert!(job["stdout"].as_str().unwrap().contains("$(touch wrong)"));
    assert!(job["stderr"].as_str().unwrap().contains("failure"));
    let suite = &job["suite"];
    assert_eq!(suite["groups"], 5);
    assert_eq!(suite["passed"], 2);
    // The timeout finishes before two other failures despite declaration order.
    assert_eq!(suite["first_failure"], "timeout");
    assert_eq!(suite["reported_tests"], 11);
    assert_eq!(suite["peak_parallelism"], 1);
    assert_eq!(suite["results"][0]["id"], "short");
    assert_eq!(suite["results"][2]["reason"], "Time limit exceeded");
    assert!(
        suite["results"][3]["reason"]
            .as_str()
            .unwrap()
            .contains("without")
    );
    assert_eq!(v["steps"][1]["blocked_by"], "test");
    assert!(!root.join("wrong").exists());
    assert_eq!(
        fs::read_to_string(root.join("ran")).unwrap(),
        "long\nshort\n"
    );
    let paths = fs::read_to_string(root.join("dirs")).unwrap();
    let names: Vec<_> = paths.lines().collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
    assert!(
        names
            .iter()
            .all(|p| Path::new(p).is_absolute() && !Path::new(p).exists())
    );
}

#[test]
fn learned_order_only_follows_successful_exact_discovery_and_still_runs_every_group() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let config = json!({"version":1,"parallelism":1,"steps":[{"id":"tests",
        "suite":{"case_memory_mib":16,"discover":["cat","groups"]}}]});
    write(&project, config);
    let list = |step: &str| {
        let groups = json!([{"id":"a","argv":["sh","-c","printf A >> trace"]},
            {"id":"b","argv":["sh","-c",step]}]);
        fs::write(project.join("groups"), groups.to_string()).unwrap();
    };
    let run = |ok| {
        let p = ci::with_cache(&project, &root.join("private"), &["run"], ok);
        p["steps"][0]["suite"]["learned"].as_bool().unwrap()
    };
    // Only the first observation needs to establish the long group.
    list("if ! test -f timed; then sleep .06; : > timed; fi; printf B >> trace");
    assert!(!run(true));
    assert!(run(true));
    assert_eq!(fs::read_to_string(project.join("trace")).unwrap(), "ABBA");
    list("sleep .04; exit 1");
    assert!(!run(false));
    assert!(!run(false));
    list("printf C >> trace");
    assert!(!run(true));
    assert_eq!(
        fs::read_to_string(project.join("trace")).unwrap(),
        "ABBAAAAC"
    );
}

#[test]
fn native_groups_honor_nested_directories_and_empty_suite_checks() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path();
    let services = root.join("services");
    fs::create_dir_all(services.join("shell/tests")).unwrap();
    fs::create_dir(services.join("py")).unwrap();
    fs::write(
        services.join("shell/tests/run.sh"),
        "test -f tests/run.sh && echo shell > ran",
    )
    .unwrap();
    let unit = services.join("py/test_value.py");
    fs::write(&unit,"import unittest\nclass Test(unittest.TestCase):\n def test_value(self): self.assertEqual('ok'.upper(), 'OK')\n").unwrap();
    let mut config = json!({"version":1,"steps":[{
    "id":"multi","cwd":"services","suite":{"case_memory_mib":40,"cases":[
     {"id":"shell","cwd":"shell","runner":"bash"},
     {"id":"py","cwd":"py","runner":"python","report":"unittest"}
    ]}}]});
    write(root, config.clone());
    let result = invoke(root, &["run"], true);
    assert_eq!(result["steps"][0]["suite"]["reported_tests"], 1);
    assert_eq!(
        fs::read_to_string(services.join("shell/ran")).unwrap(),
        "shell\n"
    );
    fs::write(unit, "import unittest\n").unwrap();
    let bad = invoke(root, &["run"], false);
    assert!(
        bad["steps"][0]["stderr"]
            .as_str()
            .unwrap()
            .contains("No passing tests")
    );
    fs::remove_file(services.join("shell/ran")).unwrap();
    config["steps"][0]["suite"]["cases"][1]["cwd"] = json!("..");
    write(root, config);
    invoke(root, &["run"], false);
    assert!(!services.join("shell/ran").exists());
}

#[test]
fn spreading_groups_is_explicit_and_never_changes_the_parent_mask() {
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path();
    // Read the mask from the program itself. A plan or a counter cannot
    // show whether the command started on the requested CPU.
    let probe = if cfg!(target_os = "linux") {
        "awk '/^Cpus_allowed_list:/{print $2}' /proc/self/status > mask"
    } else {
        "printf ordinary > mask"
    };
    let mut recipe = json!({"version":1,"steps":[{"id":"local","suite":{
        "case_memory_mib":16,"cases":[{"id":"probe","argv":["sh","-c",probe]}]
    }},{"id":"after","after":["local"],"argv":["sh","-c",probe.replace("> mask","> inherited")]}]});
    let mask = || {
        fs::read_to_string(root.join("mask"))
            .unwrap()
            .trim()
            .to_owned()
    };
    write(root, recipe.clone());
    invoke(root, &["run"], true);
    let inherited = mask();
    assert!(!inherited.is_empty());
    recipe["steps"][0]["suite"]["spread_cpus"] = json!(true);
    fs::remove_file(root.join("inherited")).unwrap();
    write(root, recipe.clone());
    let preview = invoke(root, &["plan"], true);
    assert_eq!(preview["steps"][0]["suite"]["spread_cpus"], true);
    let page = invoke(root, &["run"], true);
    assert_eq!(
        fs::read_to_string(root.join("inherited")).unwrap().trim(),
        inherited
    );
    let attempts = &page["steps"][0]["suite"]["cpu_hints"];
    #[cfg(target_os = "linux")]
    let allowed = rustix::thread::sched_getaffinity(None)
        .ok()
        .filter(|set| set.count() > 1);
    #[cfg(not(target_os = "linux"))]
    let allowed: Option<()> = None;
    assert_eq!(attempts, usize::from(allowed.is_some()));
    if allowed.is_none() {
        assert_eq!(mask(), inherited);
    }
    #[cfg(target_os = "linux")]
    if let Some(allowed) = allowed {
        let observed = mask();
        if observed == inherited {
            // A sandbox may permit reading masks but deny narrowing them.
            // Check in a disposable thread so no other test inherits it.
            assert!(
                std::thread::spawn(move || {
                    use rustix::thread::{CpuSet, sched_setaffinity};
                    let id = (0..CpuSet::MAX_CPU).find(|&n| allowed.is_set(n)).unwrap();
                    let mut one = CpuSet::new();
                    one.set(id);
                    sched_setaffinity(None, &one).is_err()
                })
                .join()
                .unwrap(),
                "the request was silently ignored on a capable host"
            );
        } else {
            assert!(allowed.is_set(observed.parse().unwrap()));
        }
    }
    recipe["steps"][0]["suite"]["spread_cpus"] = json!("true");
    write(root, recipe);
    invoke(root, &["plan"], false);
}

#[test]
fn the_schedule_floor_uses_observed_durations_and_cannot_exceed_completed_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"check","memory_mib":64,"threads":1,
            "suite":{"case_memory_mib":32,"cases":[
                {"id":"a","argv":["true"],"estimate_ms":1200},
                {"id":"b","argv":["true"],"estimate_ms":2000}
            ]}
        }]}),
    );
    let run = invoke(root, &["run", "--fresh"], true);
    let suite = &run["steps"][0]["suite"];
    let rows = suite["results"].as_array().unwrap();
    let work: u64 = rows.iter().map(|r| r["elapsed_us"].as_u64().unwrap()).sum();
    assert_eq!(suite["lower_bound_us"], work);
    let schedule = &suite["schedule"];
    assert_eq!(schedule["ceiling"], 1);
    assert_eq!(schedule["work_us"], work);
    assert_eq!(schedule["order"], "longest_first");
    assert!(schedule["execution_us"].as_u64().unwrap() >= work);
    assert_eq!(rows[0]["id"], "a");
    assert_eq!(rows[1]["id"], "b");
}
