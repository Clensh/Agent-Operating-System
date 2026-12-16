#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::json;
use std::{fs, path::Path, process::Command};

#[test]
fn managed_pool_accounts_for_every_process_and_limits_inner_threads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Two custom pools in sequential steps may use different variables.
    // The setting must not leak to a sibling even when the binary is identical.
    let check = r#"test "$FRONTEND_WORKERS" = "$AOS_THREADS"; test "$OMP_NUM_THREADS:$RAYON_NUM_THREADS" = 1:1; echo "$FRONTEND_WORKERS" > result; echo '# pass 14'"#;
    write(
        root,
        json!({"version":1,"steps":[
            {"id":"web","memory_mib":90,"threads":"auto",
             "worker_pool":{"env":"FRONTEND_WORKERS","max":3,"worker_mib":32},
             "argv":["sh","-ec",check],"report":"tap"},
            {"id":"next","memory_mib":48,"after":["web"],"argv":["sh","-ec","test -z \"$FRONTEND_WORKERS\""]}
        ]}),
    );
    let preview = invoke(root, &["plan"], true);
    let n = preview["thread_plan"]["web"].as_u64().unwrap();
    assert!((1..=3).contains(&n));
    assert_eq!(preview["memory_plan_mib"]["web"], 90 + (n - 1) * 32);
    assert!(!root.join("result").exists());
    let data = invoke(root, &["run", "--fresh"], true);
    let workers = fs::read_to_string(root.join("result"))
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    let row = &data["steps"][0];
    assert!((1..=3).contains(&workers));
    assert_eq!(row["threads"], workers);
    assert_eq!(row["reported_tests"], 14);
    assert_eq!(row["worker_pool"]["workers"], workers);
}

#[test]
fn sequential_projects_share_one_reservation_and_use_the_smallest_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let names = ["UNIT_TEST_WORKERS", "BROWSER_TEST_WORKERS"];
    let mut recipe = json!({"version":1,"steps":[{
        "id":"site","memory_mib":90,
        "worker_pool":{"env":names,"max":4,"worker_mib":48},
        "argv":["sh","-ec",r#"test "$UNIT_TEST_WORKERS:$BROWSER_TEST_WORKERS:$AOS_THREADS" = 1:1:1"#]
    }]});
    write(root, recipe.clone());
    let run = runner(root)
        .env(names[0], "3")
        .env(names[1], "1")
        .args(["run", "--fresh"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let result: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let step = &result["steps"][0];
    assert_eq!(step["worker_pool"]["workers"], 1);
    assert_eq!(step["worker_pool"]["env"], json!(names));
    assert_eq!(step["reserved_mib"], 90);
    for bad in [
        json!([]),
        json!([names[0], names[0]]),
        json!([names[0], "PATH"]),
        json!([
            "A_WORKERS",
            "B_WORKERS",
            "C_WORKERS",
            "D_WORKERS",
            "E_WORKERS",
            "F_WORKERS",
            "G_WORKERS",
            "H_WORKERS",
            "I_WORKERS"
        ]),
    ] {
        recipe["steps"][0]["worker_pool"]["env"] = bad;
        write(root, recipe.clone());
        invoke(root, &["plan"], false);
    }
}

#[test]
fn pooled_tasks_charge_descendants_and_keep_nested_threads_at_one() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"parallelism":3,"steps":[{
            "id":"waits","memory_mib":90,
            "worker_pool":{"env":"PROBE_WORKERS","max":8,"worker_mib":40,"worker_millicores":400,"worker_tasks":6,"coordinator_tasks":12},
            "argv":["sh","-ec",r#"test "$PROBE_WORKERS" = "$AOS_THREADS"; test "$OMP_NUM_THREADS:$RAYON_NUM_THREADS" = 1:1; echo "$PROBE_WORKERS" > result"#]
        }]}),
    );
    let out = runner(root)
        .env("PROBE_WORKERS", "2")
        .args(["run", "--fresh"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let n = fs::read_to_string(root.join("result"))
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    assert!((1..=2).contains(&n));
    let step = &result["steps"][0];
    assert_eq!(step["threads"], n);
    assert_eq!(step["reserved_mib"], 90 + 40 * (n - 1));
    let status = &step["worker_pool"];
    assert_eq!(status["workers"], n);
    assert_eq!(status["reserved_tasks"], 12 + 6 * n);
    assert_eq!(status["reserved_millicores"], 400 * n);
}

#[test]
fn invalid_pools_fail_during_planning() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pool = json!({"env":"VITE_WORKERS","max":2,"worker_mib":64});
    for (field, val) in [
        ("env", json!("PATH")),
        ("env", json!(null)),
        ("argument_index", json!(1)),
        ("env", json!("FOO=BAR_WORKERS")),
        ("env", json!("AOS_THREADS")),
        ("env", json!("_WORKERS")),
        ("max", json!(0)),
        ("max", json!(65)),
        ("worker_mib", json!(0)),
        ("worker_mib", json!(100)),
        ("mem_worker", json!(12)),
        ("retained_max", json!(2)),
        ("pair_millicores", json!(250)),
        ("worker_millicores", json!(249)),
        ("worker_millicores", json!(1001)),
        ("worker_millicores", json!(null)),
        ("worker_tasks", json!(0)),
        ("worker_tasks", json!(1u64 << 32)),
        ("worker_tasks", json!(null)),
        ("coordinator_tasks", json!(1)),
        ("coordinator_tasks", json!(null)),
    ] {
        let mut bad = pool.clone();
        bad[field] = val;
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"a","argv":["true"],"worker_pool":bad,"memory_mib":100,"scratch_mib":16
            }]}),
        );
        invoke(root, &["plan"], false);
    }
    for mut bad in [
        json!({"runner":"rust"}),
        json!({"argv":["true"],"threads":2}),
        json!({"argv":["true"],"cpu_millicores":500}),
        json!({"suite":{"case_memory_mib":32,"cases":[{"id":"one","argv":["true"]}]}}),
    ] {
        bad["memory_mib"] = json!(128);
        bad["id"] = json!("a");
        bad["worker_pool"] = pool.clone();
        write(root, json!({"version":1,"steps":[bad]}));
        invoke(root, &["plan"], false);
    }
}

fn runner(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aos"));
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("AOS_CONFIG", root.join("config"))
        .current_dir(root)
        .arg("ci");
    command
}

#[test]
fn disposable_node_cache_lasts_for_one_command_including_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let check = r#"cache="$NODE_COMPILE_CACHE"
        test -d "$cache" && test "$cache" = "$TMPDIR/node-compile" && test ! -f "$cache/code" || exit 3
        echo "$cache" >> where
        echo code > "$cache/code"
        exit "$1""#;
    for status in ["0", "1"] {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"js","argv":["sh","-ec",check,"test",status],
                "memory_mib":40,"scratch_mib":8,"node_compile_cache":true
            }]}),
        );
        let result = runner(root).args(["run", "--fresh"]).output().unwrap();
        assert_eq!(result.status.success(), status == "0", "{result:?}");
        let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(data["steps"][0]["node_compile_cache"], true);
    }
    let entries = fs::read_to_string(root.join("where")).unwrap();
    let paths: Vec<_> = entries.lines().collect();
    assert_eq!(paths.len(), 2);
    assert_ne!(paths[0], paths[1]);
    for path in paths {
        assert!(!Path::new(path).exists())
    }
}

#[test]
fn never_silently_change_instrumentation_or_the_operators_cache_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write_settings = |argv: Vec<&str>, scratch: u64| {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"js","argv":argv,"node_compile_cache":true,
                "memory_mib":40,"scratch_mib":scratch
            }]}),
        )
    };
    write_settings(vec!["npm", "test"], 8);
    assert!(runner(root).arg("plan").output().unwrap().status.success());
    for name in [
        "NODE_V8_COVERAGE",
        "NODE_OPTIONS",
        "NODE_DISABLE_COMPILE_CACHE",
        "NODE_COMPILE_CACHE",
        "NODE_COMPILE_CACHE_READONLY",
        "NYC_CONFIG",
    ] {
        assert!(
            !runner(root)
                .env(name, "1")
                .arg("plan")
                .output()
                .unwrap()
                .status
                .success(),
            "{name}"
        );
    }
    for option in [
        "--coverage",
        "--coverage.enabled=true",
        "--experimental-test-coverage",
        "--cpu-prof",
        "--inspect-brk=0",
        "test:coverage",
    ] {
        write_settings(vec!["node", option], 8);
        assert!(
            !runner(root).arg("plan").output().unwrap().status.success(),
            "{option}"
        );
    }
    write(
        root,
        json!({"version":1,"steps":[{"id":"js","argv":["node","test.js"],"node_compile_cache":true}]}),
    );
    assert!(!runner(root).arg("plan").output().unwrap().status.success());
}

#[test]
fn unavailable_node_line_never_falls_back_to_the_default_runtime() {
    // Declaring the wrong engine must stop the plan before any command runs.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for invalid in [
        json!("node999"),
        json!(24),
        json!(null),
        json!("../tools/node24"),
    ] {
        write(
            root,
            json!({"version":1,"steps":[{"id":"test","argv":["touch","started"],"toolchain":invalid}]}),
        );
        assert!(!runner(root).arg("run").output().unwrap().status.success());
    }
    let status = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .args(["with", "node999", "--", "touch", "started"])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(String::from_utf8_lossy(&status.stderr).contains("unknown toolchain"));
    assert!(!root.join("started").exists());
}

#[test]
fn actual_worker_counts_explain_the_limit_without_changing_test_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"parallelism":1,"steps":[
            {"id":"one","argv":["sh","-ec","echo '# pass 8'"],"memory_mib":90,
             "worker_pool":{"env":"DIAGNOSTIC_TEST_WORKERS","max":3,"worker_mib":32},"report":"tap"}
        ]}),
    );
    let run = invoke(root, &["run", "--fresh"], true);
    let step = &run["steps"][0];
    assert_eq!(step["reported_tests"], 8);
    assert_eq!(step["worker_pool"]["workers"], 1);
    assert_eq!(step["worker_pool"]["limited_by"], "parallelism");
}
