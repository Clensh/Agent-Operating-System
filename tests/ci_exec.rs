//! Exercise a real foreground process, including its I/O and termination.
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    path::Path,
    process::{Command, Stdio},
};

fn exec(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_aos"));
    cmd.current_dir(root)
        .env("AOS_CONFIG", root.join("config"))
        .env_remove("AOS_THREADS")
        .env_remove("CHECK_WORKERS")
        .args(["ci", "exec"]);
    cmd
}

#[test]
fn foreground_preserves_process_identity_arguments_and_all_streams() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // A caller-supplied command must not also run the project's pipeline.
    fs::create_dir(dir.join(".aos")).unwrap();
    fs::write(dir.join(".aos/ci.json"), "not a manifest").unwrap();
    let mut child = exec(dir)
        .env("CI", "caller")
        .args([
            "--max-threads",
            "1",
            "--",
            "sh",
            "-ec",
            r#"test "$CI:$AOS_THREADS:$GOMAXPROCS" = caller:1:1
printf '%s\n' "$$" "$1" "$2" "$3" "$4"
cat
printf 'problem\n' >&2
exit 43"#,
            "test",
            "--plan",
            "",
            "* $(touch injection)",
        ])
        .arg(OsStr::from_bytes(b"file-\xff"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.stdin.take().unwrap().write_all(b"input\0\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(43), "{out:?}");
    let mut expected = format!("{pid}\n--plan\n\n* $(touch injection)\n").into_bytes();
    expected.extend_from_slice(b"file-\xff\ninput\0\n");
    assert_eq!(out.stdout, expected);
    assert_eq!(out.stderr, b"problem\n");
    assert!(!dir.join("injection").exists());
    let signal = exec(dir)
        .args(["--", "sh", "-c", "kill -TERM $$"])
        .status()
        .unwrap();
    assert_eq!(signal.signal(), Some(15));
}

#[test]
fn planning_selects_the_same_caps_as_a_worker_pool_without_exposing_argv() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let pool = json!({"env":"CHECK_WORKERS","max":6,"worker_mib":40,"worker_tasks":2,"coordinator_tasks":2}).to_string();
    let mut cmd = exec(dir);
    cmd.env("CHECK_WORKERS", "1")
        .args(["--worker-pool", &pool, "--memory-mib", "72"]);
    let planned = cmd
        .args(["--plan", "--", "touch", "private-target"])
        .output()
        .unwrap();
    assert!(planned.status.success(), "{planned:?}");
    assert!(!dir.join("private-target").exists());
    assert!(!String::from_utf8_lossy(&planned.stdout).contains("private-target"));
    let plan: Value = serde_json::from_slice(&planned.stdout).unwrap();
    assert_eq!(plan["preview"], true);
    assert_eq!(plan["threads"], 1);
    assert_eq!(plan["reserved_mib"], 72);
    assert_eq!(plan["worker_pool"]["reserved_tasks"], 4);
    assert_eq!(plan["worker_pool"]["workers"], 1);
    let actual = exec(dir)
        .env("CHECK_WORKERS", "1")
        .args([
            "--worker-pool",
            &pool,
            "--memory-mib",
            "72",
            "--",
            "sh",
            "-ec",
            r#"printf '%s' "$CHECK_WORKERS:$AOS_THREADS:$OMP_NUM_THREADS""#,
        ])
        .output()
        .unwrap();
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"1:1:1");
    assert!(actual.stderr.is_empty());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[test]
fn bind_only_explicit_workers_and_keep_nested_threads_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let pool = json!({"max":5,"worker_mib":32}).to_string();
    let program = r#"test "$OMP_NUM_THREADS" = 1
test "$1" = "--jobs=$AOS_THREADS"
printf '%s' "$AOS_THREADS""#;
    let out = exec(temp.path())
        .args(["--memory-mib", "64", "--worker-pool", &pool])
        .args(["--", "sh", "-ec", program, "test", "--jobs=@workers"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(matches!(out.stdout.as_slice(), [b'1'..=b'5']));
    let plain = exec(temp.path())
        .args(["--", "printf", "%s", "@workers"])
        .output()
        .unwrap();
    assert_eq!(plain.stdout, b"@workers");
}

#[test]
fn refuse_unavailable_capacity_invalid_options_and_disabled_ci_before_launch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for flags in [
        &["--max-threads", "0"][..],
        &["--max-threads", "65"],
        &["--memory-mib", "0"],
        &["--worker-pool", r#"{"max":2,"worker_mib":16}"#],
        &[
            "--memory-mib",
            "64",
            "--worker-pool",
            r#"{"env":"CHECK_WORKERS","max":2,"worker_mib":16,"adaptive":true,"worker_tasks":8}"#,
        ],
        &[
            "--memory-mib",
            "64",
            "--worker-pool",
            r#"{"max":2,"worker_mib":16}"#,
        ],
        &[
            "--memory-mib",
            "64",
            "--worker-pool",
            r#"{"env":[{"name":"TEST_WORKERS","max":2,"worker_tasks":1}],"max":2,"worker_mib":16}"#,
        ],
        &["--memory-mib", "64", "--memory-mib", "65"],
        &["--plan", "--plan"],
        &["--toolchain", "invalid"],
        &["--unknown"],
    ] {
        let out = exec(root)
            .args(flags)
            .args(["--", "touch", "bad"])
            .output()
            .unwrap();
        assert!(
            !out.status.success() && !root.join("bad").exists(),
            "{flags:?} {out:?}"
        );
    }
    fs::create_dir(root.join("config")).unwrap();
    for path in ["drain", "mode"] {
        fs::write(root.join("config").join(path), "").unwrap();
        let out = exec(root).args(["--", "touch", "bad"]).output().unwrap();
        assert!(!out.status.success() && !root.join("bad").exists());
        fs::remove_file(root.join("config").join(path)).unwrap();
    }
}

#[test]
fn respect_parent_budget_and_separate_phase_limits() {
    let dir = tempfile::tempdir().unwrap();
    let pool = json!({"env":[{"name":"BUILD_WORKERS","max":3},
        {"name":"CHECK_WORKERS","max":5}],"max":5,"worker_mib":16})
    .to_string();
    let out = exec(dir.path())
        .env("BUILD_WORKERS", "1")
        .env("AOS_THREADS", "2")
        .args([
            "--worker-pool",
            &pool,
            "--memory-mib",
            "64",
            "--",
            "sh",
            "-ec",
            r#"test "$BUILD_WORKERS" = 1; test "$CHECK_WORKERS" = "$AOS_THREADS"
test "$GOMAXPROCS" = 1; printf "%s" "$AOS_THREADS""#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(matches!(out.stdout.as_slice(), [b'1'..=b'2']));
    let invalid = exec(dir.path())
        .env("BUILD_WORKERS", "0")
        .args([
            "--worker-pool",
            &pool,
            "--memory-mib",
            "64",
            "--",
            "touch",
            "bad",
        ])
        .output()
        .unwrap();
    assert!(!invalid.status.success() && !dir.path().join("bad").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_reports_memory_and_rejects_an_impossible_first_worker() {
    let dir = tempfile::tempdir().unwrap();
    let preview = exec(dir.path())
        .args(["--plan", "--", "true"])
        .output()
        .unwrap();
    assert!(preview.status.success(), "{preview:?}");
    let result: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let free = result["budget"]["memory_available_bytes"]
        .as_u64()
        .expect("Mach VM counters should yield a host estimate");
    let mib = result["budget"]["command_memory_mib"].as_u64().unwrap();
    assert!(mib <= free / (1024 * 1024));
    let refused = exec(dir.path())
        .args(["--memory-mib", "16777216", "--", "touch", "excess"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("exceeds current capacity"),
        "{refused:?}"
    );
    assert!(!dir.path().join("excess").exists());
}

#[test]
fn foreground_byte_tools_are_explicit_and_never_change_raw_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let plan = |flags: &[&str]| {
        let out = exec(dir.path())
            .args(flags)
            .args([
                "--plan",
                "--",
                "node",
                "--experimental_test_coverage",
                "private.mts",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("private.mts"));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert!(plan(&[]).get("native_bytes").is_none());
    let opt_in = plan(&["--native-bytes"]);
    assert!(opt_in["native_bytes"]["sdk"].is_boolean());
    assert_eq!(opt_in["native_bytes"]["node_preloads"], 0);
    let out = exec(dir.path())
        .args([
            "--native-bytes",
            "--",
            "sh",
            "-c",
            r#"printf '%s' "$1"; exit 19"#,
            "test",
        ])
        .arg(OsStr::from_bytes(b"file-\xff"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(19));
    assert_eq!(out.stdout, b"file-\xff");
    let refused = exec(dir.path())
        .args(["--native-bytes", "--native-bytes", "--", "touch", "marker"])
        .output()
        .unwrap();
    assert!(!refused.status.success() && !dir.path().join("marker").exists());
}
