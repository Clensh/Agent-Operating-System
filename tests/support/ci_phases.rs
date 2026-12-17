use super::{invoke, runner, write};
use serde_json::json;
use std::fs;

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
fn phases_share_only_peak_capacity_and_respect_their_own_limits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let phases = json!([{"name":"BUILD_WORKERS","max":2},{"name":"TEST_WORKERS","max":6}]);
    let mut recipe = json!({"version":1,"steps":[{
        "id":"quality","memory_mib":90,
        "worker_pool":{"env":phases,"max":6,"worker_mib":40,"worker_tasks":4,"coordinator_tasks":6},
        "argv":["sh","-ec",r#"test "$BUILD_WORKERS:$TEST_WORKERS:$OMP_NUM_THREADS" = "1:$AOS_THREADS:1"
            echo "$BUILD_WORKERS $TEST_WORKERS" > result"#]
    }]});
    write(root, recipe.clone());
    let run = |op: &[&str]| {
        let out = runner(root)
            .env("BUILD_WORKERS", "1")
            .env("TEST_WORKERS", "3")
            .args(op)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let plan = run(&["plan"]);
    let pool = &plan["steps"][0]["worker_pool"];
    assert_eq!(pool["max"], 3);
    assert_eq!(pool["env"][0]["max"], 1);
    assert_eq!(pool["env"][1]["max"], 3);
    let width = plan["thread_plan"]["quality"].as_u64().unwrap();
    assert_eq!(plan["task_plan"]["quality"], 6 + 4 * width);
    assert_eq!(
        pool["phase_workers"],
        json!({"BUILD_WORKERS":1,"TEST_WORKERS":width})
    );
    let step = &run(&["run", "--fresh"])["steps"][0];
    let n = step["threads"].as_u64().unwrap();
    assert!((1..=3).contains(&n));
    assert_eq!(
        fs::read_to_string(root.join("result")).unwrap(),
        format!("1 {n}\n")
    );
    assert_eq!(
        step["worker_pool"]["phase_workers"],
        json!({"BUILD_WORKERS":1,"TEST_WORKERS":n})
    );
    assert_eq!(step["reserved_mib"], 90 + (n - 1) * 40);
    assert_eq!(step["worker_pool"]["reserved_tasks"], 6 + 4 * n);
    for bad in [
        json!([phases[0], phases[0]]),
        json!([phases[0], "TEST_WORKERS"]),
        json!([{"name":"A_WORKERS","max":0}]),
        json!([{"name":"A_WORKERS","max":7}]),
        json!([{"name":"A_WORKERS","max":2,"threads":3}]),
        json!([{"name":"A_WORKERS","max":2,"worker_mib":0}]),
        json!([{"name":"A_WORKERS","max":2,"worker_mib":41}]),
        json!([{"name":"A_WORKERS","max":2,"worker_mib":null}]),
        json!([{"name":"A_WORKERS","max":2,"worker_tasks":0}]),
        json!([{"name":"A_WORKERS","max":2,"worker_tasks":5}]),
        json!([{"name":"A_WORKERS","max":2,"worker_tasks":null}]),
        json!([{"name":"PATH","max":2}]),
    ] {
        recipe["steps"][0]["worker_pool"]["env"] = bad;
        write(root, recipe.clone());
        invoke(root, &["plan"], false);
    }
    recipe["steps"][0]["worker_pool"]["env"] = phases;
    recipe["steps"][0]["worker_pool"]["adaptive"] = true.into();
    write(root, recipe);
    invoke(root, &["plan"], false);
}
