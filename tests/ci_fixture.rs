#[path = "support/ci.rs"]
mod ci;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

// Keep the workspace cache and project on the build volume. A small
// disposable TMPDIR must neither disable disk copies nor break hard links.
fn workspace() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

fn pipeline(producer: &str, check: &str) -> Value {
    let groups = (0..5)
        .map(|id| {
            json!({"id":format!("group{id}"),
        "argv":["sh","-ec",check,"case",id.to_string()]})
        })
        .collect::<Vec<_>>();
    json!({"version":1,"steps":[{"id":"integration",
        "suite":{"case_memory_mib":8,"fixture":{
            "argv":["sh","-ec",producer],"max_mib":1
        },"cases":groups}},
        {"id":"after","argv":["sh","-ec","test -z \"$AOS_FIXTURE\";touch complete"],"after":["integration"]}]})
}

#[test]
fn fixture_generation_runs_once_per_invocation_and_each_group_writes_an_independent_copy() {
    let home = workspace();
    let root = home.path().join("repo");
    let cache = home.path().join("cache");
    ci::write(
        &root,
        pipeline(
            r#"echo built >> builds
               printf '%s\n' "$AOS_FIXTURE" >> paths
               cp expected "$AOS_FIXTURE""#,
            r#"printf '%s\n' "$AOS_FIXTURE" >> paths
               cmp expected "$AOS_FIXTURE"
               echo "$1" > "$AOS_FIXTURE"
               read -r value < "$AOS_FIXTURE"
               test "$value" = "$1"
               echo "$1" >> ran"#,
        ),
    );
    let plan = ci::invoke(&root, &["plan"], true);
    assert_eq!(plan["steps"][0]["suite"]["fixture"], true);
    assert!(!root.join("builds").exists());
    for (i, args) in [vec!["run"], vec!["run", "--fresh"], vec!["run"]]
        .iter()
        .enumerate()
    {
        // Check every byte on either side of the copy buffer boundary,
        // including a different prefix on each invocation.
        let mut bytes = "built\n".repeat(i + 1).into_bytes();
        bytes.extend((0..278528).map(|offset| (offset % 251) as u8));
        fs::write(root.join("expected"), &bytes).unwrap();
        let v = ci::with_cache(&root, &cache, args, true);
        let fixture = &v["steps"][0]["suite"]["fixture"];
        assert_eq!(fixture["copies"], 5);
        assert!(fixture["reflinks"].as_u64().unwrap() <= 5);
        assert_eq!(fixture["bytes"], bytes.len());
        assert_eq!(fs::read(root.join("expected")).unwrap(), bytes);
        assert!(root.join("complete").is_file());
        assert_eq!(
            fs::read_to_string(root.join("builds")).unwrap(),
            "built\n".repeat(i + 1)
        );
    }
    let trace = fs::read_to_string(root.join("ran")).unwrap();
    let mut ran = trace.lines().collect::<Vec<_>>();
    ran.sort_unstable();
    assert_eq!(
        ran,
        [
            "0", "0", "0", "1", "1", "1", "2", "2", "2", "3", "3", "3", "4", "4", "4"
        ]
    );
    let paths = fs::read_to_string(root.join("paths")).unwrap();
    assert_eq!(paths.lines().collect::<HashSet<_>>().len(), 18);
    assert!(
        paths
            .lines()
            .all(|p| Path::new(p).is_absolute() && !Path::new(p).exists())
    );
}

#[test]
fn ram_fixtures_charge_the_source_and_every_concurrent_copy() {
    let home = workspace();
    let root = home.path().join("repo");
    let cache = home.path().join("cache");
    let mut recipe = pipeline(
        r#"echo clean > "$AOS_FIXTURE""#,
        r#"read -r value < "$AOS_FIXTURE"; test "$value" = clean; echo "$1" > "$AOS_FIXTURE""#,
    );
    recipe["steps"][0]["suite"]["fixture"]["scratch"] = json!(true);
    recipe["steps"][0]["scratch_mib"] = json!(1);
    ci::write(&root, recipe.clone());
    ci::invoke(&root, &["plan"], false);
    recipe["steps"][0]["scratch_mib"] = json!(2);
    ci::write(&root, recipe);
    let data = ci::with_cache(&root, &cache, &["run"], true);
    let step = &data["steps"][0];
    let fixture = &step["suite"]["fixture"];
    assert_eq!(fixture["copies"], 5);
    assert_eq!(fixture["scratch"], step["scratch"] == "tmpfs");
    if fixture["scratch"] == true {
        assert_eq!(step["suite"]["peak_parallelism"], 1);
        assert_eq!(fixture["reflinks"], 0);
    }
}

#[test]
fn bad_fixture_never_starts_a_consumer_or_publishes_data() {
    let home = workspace();
    let root = home.path().join("repo");
    let cache = home.path().join("cache");
    for prepare in [
        "exit 7",
        "true",
        r#": > "$AOS_FIXTURE""#,
        r#"mkdir "$AOS_FIXTURE""#,
        r#"mkfifo "$AOS_FIXTURE""#,
        r#"ln -s .aos/ci.json "$AOS_FIXTURE""#,
        r#"ln .aos/ci.json "$AOS_FIXTURE""#,
        r#"echo data > "$AOS_FIXTURE"; touch "$AOS_FIXTURE-wal""#,
        r#"dd if=/dev/zero of="$AOS_FIXTURE" bs=1024 count=1025 2>/dev/null"#,
    ] {
        ci::write(&root, pipeline(prepare, "touch wrong"));
        let v = ci::with_cache(&root, &cache, &["run"], false);
        assert_eq!(v["steps"][0]["ok"], false, "{prepare}");
        assert_eq!(v["steps"][1]["blocked_by"], "integration");
        assert!(!root.join("wrong").exists());
        assert!(!root.join("complete").exists());
        assert_eq!(
            fs::read_dir(cache.join("agent-os/ci-v1")).unwrap().count(),
            0
        );
    }
    let mut bad = pipeline("touch wrong", "true");
    bad["steps"][0]["suite"]["fixture"]["max_mib"] = json!(257);
    ci::write(&root, bad);
    ci::invoke(&root, &["plan"], false);
}
