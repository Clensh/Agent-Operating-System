mod support;

use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};
use support::git;

#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
#[path = "support/ci_sdk.rs"]
mod ci_sdk;

#[test]
fn validate_the_whole_dag_before_work_and_do_not_execute_during_preview() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let valid = json!({"id":"first","argv":["touch","started"]});
    for invalid in [
        json!({"id":"later","runner":"unknown"}),
        json!({"id":"later","argv":["true"],"memory_mib":32,"scratch_mib":32}),
        json!({"id":"later","argv":["true"],"timeout_ms":7_200_001}),
        json!({"id":"later","argv":["true"],"runner":"go"}),
        json!({"id":"later","argv":["true"],"after":["later"]}),
        json!({"id":"later","argv":["true"],"typo":1}),
        json!({"id":"later","argv":["true"],"cwd":".."}),
        json!({"id":"later","argv":["true"],"threads":"auto","cpu_millicores":50}),
        json!({"id":"later","argv":["true"],"inputs":["a/../b"]}),
        json!({"id":"first","argv":["true"]}),
    ] {
        write(root, json!({"version":1,"steps":[valid,invalid]}));
        invoke(root, &["run"], false);
    }
    write(
        root,
        json!({"version":1,"timeout_ms":7_200_001,"steps":[valid]}),
    );
    invoke(root, &["run"], false);
    write(
        root,
        json!({"version":1,"timeout_ms":7_200_000,"steps":[
            {"id":"first","argv":["touch","started"],"estimate_ms":1_800_000,"timeout_ms":3_600_000}
        ]}),
    );
    let preview = invoke(root, &["plan"], true);
    assert_eq!(preview["waves"], json!([["first"]]));
    assert!(!root.join("started").exists());
    fs::rename(root.join(".aos/ci.json"), root.join("indirect")).unwrap();
    symlink("../indirect", root.join(".aos/ci.json")).unwrap();
    invoke(root, &["run"], false);
    assert!(!root.join("started").exists());
}

#[test]
fn startup_wait_is_bounded_and_charges_nothing_when_the_graph_fits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let step = json!({"id":"first","argv":["touch","started"],"memory_mib":1});
    for invalid in [json!(-1), json!(30_001), json!(true)] {
        write(
            root,
            json!({"version":1,"capacity_wait_ms":invalid,"steps":[step]}),
        );
        invoke(root, &["run"], false);
        assert!(!root.join("started").exists());
    }
    write(
        root,
        json!({"version":1,"capacity_wait_ms":30_000,"steps":[step]}),
    );
    let preview = invoke(root, &["plan"], true);
    assert_eq!(preview["capacity_wait_limit_ms"], 30_000);
    assert!(!root.join("started").exists());
    let finished = invoke(root, &["run", "--fresh"], true);
    assert_eq!(finished["capacity_wait_ms"], 0);
    assert_eq!(finished["capacity_wait_limit_ms"], 30_000);
    assert!(root.join("started").is_file());
}

#[test]
fn bottleneck_first_declaration_order_reporting_failure_isolation_and_timeouts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"parallelism":1,"steps":[
            {"id":"small","argv":["sh","-c","echo C >> done; printf $CI"]},
            {"id":"start","argv":["sh","-c","echo A >> done"]},
            {"id":"build","argv":["sh","-c","echo B >> done; exit 7"],"after":["start"],"estimate_ms":900},
            {"id":"blocked","argv":["touch","wrong"],"after":["build"]},
            {"id":"timeout","argv":["sleep","5"],"timeout_ms":20}
        ]}),
    );
    let v = invoke(root, &["run"], false);
    assert_eq!(v["priority"][0], "start");
    assert_eq!(v["steps"][0]["stdout"], "true");
    assert_eq!(v["steps"][2]["code"], 7);
    assert_eq!(v["steps"][3]["blocked_by"], "build");
    assert_eq!(v["steps"][4]["reason"], "Time limit exceeded");
    assert!(!root.join("wrong").exists());
    assert_eq!(fs::read_to_string(root.join("done")).unwrap(), "A\nB\nC\n");
}

#[test]
fn disposable_commands_get_separate_directories_and_cleanup_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let script = r#"set -e
        test "$TMPDIR" = "$TEMP" && test "$TMP" = "$TEST_TMPDIR"
        test ! -f "$TMPDIR/fixture"
        touch "$TMPDIR/fixture"
        printf '%s' "$TMPDIR"
        exit "$1""#;
    write(
        root,
        json!({"version":1,"steps":[
            {"id":"one","argv":["sh","-c",script,"sh","0"],"scratch_mib":8},
            {"id":"two","argv":["sh","-c",script,"sh","7"],"scratch_mib":8}
        ]}),
    );
    let v = invoke(root, &["run"], false);
    let steps = v["steps"].as_array().unwrap();
    assert_eq!(steps[0]["code"], 0);
    assert_eq!(steps[1]["code"], 7);
    assert_ne!(steps[0]["stdout"], steps[1]["stdout"]);
    for job in steps {
        assert!(matches!(job["scratch"].as_str(), Some("system" | "tmpfs")));
        let path = Path::new(job["stdout"].as_str().unwrap());
        assert!(path.is_absolute() && !path.exists());
    }
}

#[test]
fn changed_graph_covers_staged_and_untracked_paths_and_rejects_stale_results() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        json!({"version":1,"steps":[
            {"id":"base","argv":["true"],"inputs":["base"]},
            {"id":"lib","argv":["true"],"inputs":["src"],"after":["base"]},
            {"id":"other","argv":["true"],"inputs":["src2"],"after":["base"]},
            {"id":"use","argv":["true"],"inputs":["app"],"after":["lib"]},
            {"id":"audit","argv":["true"]}
        ]}),
    );
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/file"), "old").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "fixture"]);
    fs::write(root.join("src/file"), "new").unwrap();
    git(root, &["add", "."]);
    fs::write(root.join("src/file"), "old").unwrap();
    let subset = invoke(root, &["run", "--base", "HEAD"], true);
    assert_eq!(subset["scope"]["omitted"], json!(["other"]));
    assert_eq!(subset["steps"].as_array().unwrap().len(), 4);
    let digest = subset["checked_sha256"].as_str().unwrap();
    fs::write(root.join("src/extra"), "extra").unwrap();
    invoke(root, &["run", "--expect", digest], false);
    fs::remove_file(root.join("src/file")).unwrap();
    assert_eq!(
        invoke(root, &["plan", "--base", "HEAD"], true)["scope"]["omitted"],
        json!(["other"])
    );
    fs::write(root.join("package-lock.json"), "{}").unwrap();
    for base in ["HEAD", "missing"] {
        assert_eq!(
            invoke(root, &["plan", "--base", base], true)["scope"]["full"],
            true
        );
    }
    write(
        root,
        json!({"version":1,"steps":[{"id":"stale","argv":["sh","-c","echo '{}' > .aos/ci.json"]}]}),
    );
    let stale = invoke(root, &["run"], false);
    assert_eq!(stale["reason"], "CI manifest changed during execution");
}

#[test]
fn init_detects_a_native_suite_and_never_overwrites_a_project_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/test_sum.py"),"import unittest\nclass Suite(unittest.TestCase):\n def test_sum(self): self.assertEqual(4,2+2)\n").unwrap();
    let value = invoke(root, &["init"], true);
    assert!(
        value["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["runner"] == "python")
    );
    invoke(root, &["init", "rust"], false);
    let output = invoke(root, &["run"], true);
    assert!(
        output["steps"][0]["stderr"]
            .as_str()
            .unwrap()
            .contains("Ran 1 test")
    );
    fs::write(root.join("tests/test_sum.py"), "").unwrap();
    invoke(root, &["run"], false);
}

#[test]
fn private_scratch_is_explicit_and_reserved_for_each_selected_runner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for bad in ["0", "2049", "python"] {
        invoke(root, &["init", "--scratch-mib", bad, "node"], false);
    }
    invoke(
        root,
        &["init", "--scratch-mib", "1", "--scratch-mib", "8", "rust"],
        false,
    );
    assert!(!root.join(".aos").exists());
    let value = invoke(
        root,
        &["init", "python", "--scratch-mib", "64", "node"],
        true,
    );
    assert_eq!(
        value["steps"],
        json!([
            {"id":"python","runner":"python","memory_mib":192,"scratch_mib":64},
            {"id":"node","runner":"node","memory_mib":192,"scratch_mib":64}
        ])
    );
    invoke(root, &["plan"], true);
}

#[test]
fn init_cannot_follow_a_redirected_configuration_directory() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), dir.path().join(".aos")).unwrap();
    invoke(dir.path(), &["init", "rust"], false);
    assert!(!outside.path().join("ci.json").exists());
}

#[test]
fn action_preserves_failures_and_treats_the_base_and_build_output_as_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"steps":[
            {"id":"failing","argv":["sh","-c","echo '::warning::example'; exit 5"]},
            {"id":"downstream","after":["failing"],"argv":["true"]}
        ]}),
    );
    let run = Command::new("python3")
        .current_dir(root)
        .env("AOS_CONFIG", root.join("config"))
        .env("XDG_CACHE_HOME", root.join(".cache"))
        .env("AOS_ACTION_BINARY", env!("CARGO_BIN_EXE_aos"))
        .env("AOS_ACTION_BASE", "HEAD; touch unexpected")
        // A supplied CLI needs no download workspace, even if RUNNER_TEMP is unusable.
        .env("RUNNER_TEMP", root.join(".aos/ci.json"))
        .args([
            "-IB",
            concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/run-action"),
        ])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(!root.join("unexpected").exists());
    let log = String::from_utf8(run.stdout).unwrap();
    let token = log
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("::stop-commands::"))
        .unwrap_or_else(|| {
            panic!(
                "action failed to start: {}",
                String::from_utf8_lossy(&run.stderr)
            )
        });
    assert_eq!(token.len(), 48);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(log.ends_with(&format!("::{token}::\n")));
    assert!(log.contains("failed  failing") && log.contains("skipped  downstream"));
    assert!(log.contains("::warning::example"));
}

#[test]
fn successful_graph_learns_costs_but_never_skips_work_or_owns_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let cache = dir.path().join("private");
    write(
        &root,
        json!({"version":1,"parallelism":1,"steps":[
            {"id":"fixed","argv":["true"],"estimate_ms":1},
            {"id":"short","argv":["sh","-c","echo short >> ran"]},
            {"id":"long","argv":["sh","-ec","echo long >> ran; if ! test -f timed; then sleep 0.05; : > timed; fi"]}
        ]}),
    );
    let invoke = |args: &[&str]| {
        let run = Command::new(env!("CARGO_BIN_EXE_aos"))
            .current_dir(&root)
            .env("XDG_CACHE_HOME", &cache)
            .env("AOS_CONFIG", root.join("config"))
            .arg("ci")
            .args(args)
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        serde_json::from_slice::<Value>(&run.stdout).unwrap()
    };
    let cold = invoke(&["plan"]);
    assert!(!cache.exists());
    assert_eq!(cold["priority"][0], "short");
    invoke(&["run"]);
    let warm = invoke(&["plan"]);
    assert_eq!(warm["steps"][0]["estimate_ms"], 1);
    assert!(warm["steps"][0]["observed_ms"].is_null());
    assert!(warm["steps"][2]["observed_ms"].as_u64().unwrap() >= 20);
    assert_eq!(warm["priority"][0], "long");
    let next = invoke(&["run"]);
    assert_eq!(next["priority"], warm["priority"]);
    assert_eq!(
        fs::read_to_string(root.join("ran")).unwrap(),
        "short\nlong\nlong\nshort\n"
    );
    let path = cache
        .join("agent-os/ci-v1/timings")
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut padded = fs::read(&path).unwrap();
    padded.resize(256 + 3 * 16 + 1, b' ');
    fs::write(&path, padded).unwrap();
    assert_eq!(invoke(&["plan"])["priority"], cold["priority"]);
    fs::write(&path, "{").unwrap();
    assert_eq!(invoke(&["plan"])["priority"], cold["priority"]);
    let fresh = invoke(&["run", "--fresh"]);
    assert_eq!(fresh["priority"], cold["priority"]);
    assert_eq!(
        fs::read_to_string(root.join("ran")).unwrap(),
        "short\nlong\nlong\nshort\nshort\nlong\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "{");
}

#[test]
fn an_ignored_manifest_cannot_execute_under_a_git_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    fs::write(root.join(".gitignore"), ".aos/\n").unwrap();
    git(root, &["add", ".gitignore"]);
    let digest = agent_os::project::Git
        .fingerprint(root)
        .unwrap()
        .sha256
        .unwrap();
    write(
        root,
        json!({"version":1,"steps":[{"id":"check","argv":["touch","started"]}]}),
    );
    assert_eq!(
        agent_os::project::Git
            .fingerprint(root)
            .unwrap()
            .sha256
            .as_ref(),
        Some(&digest)
    );
    invoke(root, &["run", "--expect", &digest], false);
    assert!(!root.join("started").exists());
}

#[test]
fn native_byte_adapters_require_explicit_test_step_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let body = json!({"id":"group","native_bytes":true,
        "suite":{"case_memory_mib":8,"cases":[{"id":"plain","argv":["sh","-ec","printf 'ordinary'"]}]}});
    let direct =
        json!({"id":"direct","argv":["sh","-ec","test -z \"$AOS_BYTES_SDK\""],"after":["group"]});
    ci::write(root, json!({"version":1,"steps":[body,direct]}));
    let plan = ci::invoke(root, &["plan"], true);
    assert_eq!(plan["steps"][0]["native_bytes"], true);
    let result = ci::invoke(root, &["run", "--fresh"], true);
    assert!(result["steps"][0]["native_bytes"]["sdk"].is_boolean());
    assert_eq!(result["steps"][0]["native_bytes"]["node_preloads"], 0);
    assert!(result["steps"][1].get("native_bytes").is_none());
    for bad in [Value::Null, json!("false"), json!(1)] {
        let mut step = body.clone();
        step["native_bytes"] = bad;
        ci::write(root, json!({"version":1,"steps":[step]}));
        ci::invoke(root, &["plan"], false);
    }
}

#[test]
fn nested_ci_never_inherits_a_parent_steps_byte_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cases = json!([{"id":"check","argv":["sh","-ec",
        r#"test "$AOS_BYTES_SDK" != "outside" && test -s "$AOS_FIXTURE""#]}]);
    fs::write(root.join("cases.json"), cases.to_string()).unwrap();
    ci::write(
        root,
        json!({"version":1,"steps":[{"id":"step","native_bytes":true,
        "suite":{"case_memory_mib":8,
            "discover":["sh","-ec",r#"test -z "$AOS_BYTES_SDK"; cat cases.json"#],
            "fixture":{"argv":["sh","-ec",
                r#"test -z "$AOS_BYTES_SDK"; echo ready > "$AOS_FIXTURE""#],"max_mib":1}
        }}]}),
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(root)
        .env("AOS_CONFIG", root.join("config"))
        .env("XDG_CACHE_HOME", cache.path())
        .env("AOS_BYTES_SDK", "outside")
        .args(["ci", "run", "--fresh"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
