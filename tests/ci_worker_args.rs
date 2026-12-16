#[path = "support/ci.rs"]
mod ci;

use ci::{invoke, write};
use serde_json::json;

#[test]
fn bind_the_admitted_count_as_one_argument_without_a_shell() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (flag, value) in [
        ("-n", "@workers"),
        ("--", "--jobs=@workers"),
        ("--", "-test.parallel=@workers"),
    ] {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"runner","argv":["printf","%s\\n",flag,value,"* literal"],
                "worker_pool":{"max":3,"worker_mib":40},"memory_mib":90
            }]}),
        );
        let report = invoke(root, &["run", "--fresh"], true);
        let row = &report["steps"][0];
        let n = row["threads"].as_u64().unwrap();
        assert!((1..=3).contains(&n));
        assert_eq!(row["worker_pool"]["workers"], n);
        assert_eq!(row["worker_pool"]["argument_index"], 3);
        assert!(row["worker_pool"].get("env").is_none());
        let bound = value.replace("@workers", &n.to_string());
        assert_eq!(
            row["stdout"].as_str().unwrap().lines().collect::<Vec<_>>(),
            [flag, &bound, "* literal"]
        );
    }
}

#[test]
fn a_pool_without_env_needs_exactly_one_numeric_argument_position() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for args in [
        vec!["true"],
        vec!["@workers", "true"],
        vec!["echo", "@workers", "@workers"],
        vec!["echo", "--=@workers"],
        vec!["echo", "--test.=@workers;"],
        vec!["echo", "a=@workers"],
        vec!["echo", "--arg=--workers=@workers"],
        vec!["echo", "echo @workers"],
        vec!["echo", "--workers=@workers", "extra@workers"],
    ] {
        write(
            root,
            json!({"version":1,"steps":[{
                "id":"runner","argv":args,"memory_mib":90,
                "worker_pool":{"max":3,"worker_mib":40}
            }]}),
        );
        invoke(root, &["plan"], false);
    }
}

#[test]
fn existing_environment_pools_keep_literal_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        json!({"version":1,"steps":[{
            "id":"keep","argv":["printf","%s","@workers"],"memory_mib":90,
            "worker_pool":{"env":"TEAM_WORKERS","max":2,"worker_mib":40}
        }]}),
    );
    let report = invoke(root, &["run", "--fresh"], true);
    let row = &report["steps"][0];
    assert_eq!(row["stdout"], "@workers");
    assert!(row["worker_pool"].get("argument_index").is_none());
}

#[test]
fn adaptive_pools_need_a_task_estimate_and_no_fixed_cpu_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut recipe = json!({"version":1,"steps":[{
        "id":"probe","argv":["true","@workers"],"memory_mib":128,
        "worker_pool":{"max":4,"worker_mib":60,"adaptive":true}
    }]});
    for other in [
        json!({}),
        json!({"worker_millicores":500,"worker_tasks":16}),
        json!({"worker_tasks":16,"adaptive":null}),
        json!({"worker_tasks":16,"adaptive":1}),
    ] {
        let mut bad = recipe.clone();
        bad["steps"][0]["worker_pool"]
            .as_object_mut()
            .unwrap()
            .extend(other.as_object().unwrap().clone());
        write(root, bad);
        invoke(root, &["plan"], false);
    }
    recipe["steps"][0]["worker_pool"]["worker_tasks"] = json!(16);
    write(root, recipe);
    invoke(root, &["plan"], true);
}
