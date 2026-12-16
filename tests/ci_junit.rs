//! JUnit files belong to one invocation. Match the actual test identities even
//! when a parallel runner emits them in a different order with new durations.
#[path = "support/ci.rs"]
mod ci;
use ci::{invoke, write};
use serde_json::{Value, json};
use std::fs;

fn request(xml: &str, report: Value) -> Value {
    json!({"id":"verify","report":report, "argv":["sh","-ec",
            r#"test "$2" = "$AOS_THREADS"; out=${1#--out=}; test ! -e "$out"
printf %s "$3" >"$out";printf %s "$out" > used"#, "sh", "--out=@junit", "@workers", xml],
         "memory_mib":90, "worker_pool":{"max":2,"worker_mib":32,"worker_tasks":12,"adaptive":true}})
}

#[test]
fn same_count_cannot_substitute_cases_or_skip_status() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |xml: &str, report: Value, ok: bool| {
        write(root, json!({"version":1,"steps":[request(xml,report)]}));
        let result = invoke(root, &["run", "--fresh"], ok);
        let path = fs::read_to_string(root.join("used")).unwrap();
        assert!(!std::path::Path::new(&path).exists());
        result["steps"][0].clone()
    };
    let start = r#"<?xml version="1.0"?><testsuites tests="3"><testsuite name="math" failures="0" errors="0" skipped="1" tests="3">
       <testcase name="sqrt" classname="calc" time="1.25"/><testcase name="a&amp;b" time="0.000002"/>
       <testcase name="log"><skipped/></testcase></testsuite></testsuites>"#;
    let first = run(start, json!("junit"), true);
    assert_eq!(first["reported_tests"], 2);
    let counters = &first["junit"];
    assert_eq!(counters["listed"], 3);
    assert_eq!(counters["skipped"], 1);
    assert_eq!(counters["timed"], 2);
    assert_eq!(counters["case_us"], 1_250_002);
    let key = counters["inventory_sha256"].as_str().unwrap();
    assert_eq!(key.len(), 64);
    let pinned = json!({"format":"junit","expected":2,"listed":3,"inventory_sha256":key});
    let again = r#"<testsuite name="math"><testcase name="log"><skipped message="off"/></testcase>
        <testcase name="a&#38;b" time="0.672"/><testcase name="sqrt" classname="calc"/></testsuite>"#;
    let observed = run(again, pinned.clone(), true);
    assert_eq!(observed["junit"]["inventory_sha256"], key);
    assert_eq!(observed["junit"]["timed"], 1);
    for changed in [
        again.replace("sqrt", "abs"),
        again.replace("calc", "other"),
        again.replace("math", "other"),
        again
            .replace("log", "swap")
            .replace("sqrt", "log")
            .replace("swap", "sqrt"),
    ] {
        let row = run(&changed, pinned.clone(), false);
        assert!(row["reported_tests"].is_null());
        assert_ne!(row["junit"]["inventory_sha256"], key);
        assert!(row["reason"].as_str().unwrap().contains("inventory"));
    }
    run(again, json!({"format":"junit","expected":3}), false);
    run(
        again,
        json!({"format":"junit","expected":2,"listed":4}),
        false,
    );
}

#[test]
fn case_reports_use_isolated_paths_and_never_resurrect_a_failed_exit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let spec = |id: &str, code| {
        json!({"id":id,"report":"junit","argv":["sh","-ec",
        r#"test ! -e "$1";printf '<testsuite><testcase name="%s"/></testsuite>' "$0" > "$1"
echo "$1" > "$0";exit "$2""#,id,"@junit",format!("{code}")]})
    };
    for code in [0, 1] {
        write(
            root,
            json!({"version":1,"steps":[{"id":"multi","suite":{"case_memory_mib":48,
            "cases":[spec("alpha",0),spec("beta",code)]}}]}),
        );
        let result = invoke(root, &["run", "--fresh"], code == 0);
        let suite = &result["steps"][0]["suite"];
        assert_eq!(suite["reported_tests"], 2 - code);
        assert_eq!(suite["results"][0]["junit"]["listed"], 1);
        assert_ne!(
            fs::read_to_string(root.join("alpha")).unwrap(),
            fs::read_to_string(root.join("beta")).unwrap()
        );
        if code != 0 {
            assert!(suite["results"][1]["reported_tests"].is_null());
        }
    }
}

#[test]
fn report_paths_cannot_import_old_or_special_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = "<testsuite><testcase name='real'/></testsuite>";
    fs::write(root.join("old"), original).unwrap();
    for cmd in [
        "true",
        "ln -s $PWD/old \"$1\"",
        "ln old \"$1\"",
        "mkfifo \"$1\"",
        "mkdir \"$1\"",
    ] {
        write(
            root,
            json!({"version":1,"steps":[{"id":"read","argv":["sh","-ec",cmd,"test","@junit"],
            "report":"junit","timeout_ms":2000}]}),
        );
        let result = invoke(root, &["run", "--fresh"], false);
        assert_eq!(result["steps"][0]["ok"], false);
        assert!(result["steps"][0]["reported_tests"].is_null());
        assert!(
            result["steps"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("JUnit")
        );
    }
    assert_eq!(fs::read_to_string(root.join("old")).unwrap(), original);
}

#[test]
fn report_placeholders_require_one_literal_location() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for argv in [
        json!(["echo"]),
        json!(["@junit", "out"]),
        json!(["echo", "@junit", "@junit"]),
        json!(["echo", "file-@junit"]),
        json!(["sh", "-c", "echo @junit"]),
        json!(["echo", "--out=@junit:extra"]),
    ] {
        write(
            root,
            json!({"version":1,"steps":[{"id":"test","argv":argv,"report":"junit"}]}),
        );
        invoke(root, &["plan"], false);
    }
    for report in [
        json!({"format":"junit","expected":1,"inventory_sha256":"short"}),
        json!({"format":"junit","expected":1,"files":1}),
        json!({"format":"vitest","expected":1,"inventory_sha256":"0".repeat(64)}),
    ] {
        write(root, json!({"version":1,"steps":[request("x",report)]}));
        invoke(root, &["plan"], false);
    }
}
