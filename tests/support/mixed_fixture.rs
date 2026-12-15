use super::{ci, pipeline, workspace};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn mix() -> Value {
    let mut recipe = pipeline(
        r#"echo built >> builds; echo original > "$AOS_FIXTURE"; echo "$AOS_FIXTURE" > source"#,
        r#"if test "$1" = 2; then
             test -z "${AOS_FIXTURE+x}"; touch without; exit
           fi
           read -r value < "$AOS_FIXTURE"; test "$value" = original
           if test "$1" = 0 || test "$1" = 4; then
             echo "$1" > "$AOS_FIXTURE"
             read -r value < "$AOS_FIXTURE"; test "$value" = "$1"
             touch "$AOS_FIXTURE-wal"
           else
             test -n "$(find "$AOS_FIXTURE" -type f -perm 0400 -print)"
           fi
           echo "$AOS_FIXTURE" > "path-$1""#,
    );
    let suite = &mut recipe["steps"][0]["suite"];
    for (i, mode) in [
        (0, "private"),
        (1, "read_only"),
        (2, "none"),
        (3, "read_only"),
    ] {
        suite["cases"][i]["fixture_access"] = json!(mode);
    }
    recipe
}

#[test]
fn shared_readers_never_alias_writers_and_unrelated_cases_get_no_input() {
    let home = workspace();
    for (label, scratch) in [("manifest", false), ("discover", true)] {
        let root = home.path().join(label);
        let mut recipe = mix();
        let step = &mut recipe["steps"][0];
        if scratch {
            step["scratch_mib"] = json!(2);
            let suite = step["suite"].as_object_mut().unwrap();
            suite.get_mut("fixture").unwrap()["scratch"] = json!(true);
            let input = suite.remove("cases").unwrap().to_string();
            suite.insert("discover".into(), json!(["printf", "%s", input]));
        }
        ci::write(&root, recipe);
        let preview = ci::invoke(&root, &["plan"], true);
        let suite = &preview["steps"][0]["suite"];
        assert_eq!(suite["dynamic"], scratch);
        assert!(suite["fixture"] == true && suite["read_only"] == false);
        if scratch {
            assert!(suite["readers"].is_null() && suite["writers"].is_null());
        } else {
            assert_eq!(suite["readers"], 2);
            assert_eq!(suite["writers"], 2);
        }
        assert!(!root.join("builds").exists());
        let data = ci::with_cache(&root, &home.path().join("cache"), &["run", "--fresh"], true);
        let result = &data["steps"][0]["suite"];
        assert_eq!(result["passed"], 5, "{data}");
        let fixture = &result["fixture"];
        let shared = cfg!(target_os = "linux");
        assert_eq!(fixture["shared"], shared);
        assert_eq!(fixture["read_only"], false);
        assert_eq!(fixture["readers"], 2);
        assert_eq!(fixture["writers"], 2);
        assert_eq!(fixture["copies"], if shared { 3 } else { 4 });
        assert_eq!(fs::read_to_string(root.join("builds")).unwrap(), "built\n");
        assert!(root.join("without").is_file() && root.join("complete").is_file());
        let [a, b, c, d, source] = ["path-0", "path-1", "path-3", "path-4", "source"].map(|file| {
            let p = fs::read_to_string(root.join(file)).unwrap();
            assert!(!Path::new(p.trim()).exists());
            p
        });
        assert_eq!(b == c, shared);
        assert!(a != d && a != b && a != c && d != b && d != c);
        assert!([a, b, c, d].iter().all(|p| p != &source));
    }
}

#[test]
fn validate_access_before_production_including_discovery() {
    let home = workspace();
    let root = home.path().join("repo");
    for access in [json!("copy"), json!(null), json!(false)] {
        let mut recipe = mix();
        recipe["steps"][0]["suite"]["cases"][0]["fixture_access"] = access;
        ci::write(&root, recipe);
        ci::invoke(&root, &["plan"], false);
    }
    let mut recipe = mix();
    let mut suite = recipe["steps"][0]["suite"].clone();
    suite.as_object_mut().unwrap().remove("fixture");
    recipe["steps"][0]["suite"] = suite;
    ci::write(&root, recipe);
    ci::invoke(&root, &["plan"], false);
    let mut recipe = mix();
    recipe["steps"][0]["suite"]["fixture"]["read_only"] = json!(true);
    ci::write(&root, recipe.clone());
    ci::invoke(&root, &["plan"], false);
    let suite = recipe["steps"][0]["suite"].as_object_mut().unwrap();
    let input = suite.remove("cases").unwrap().to_string();
    suite.insert("discover".into(), json!(["printf", "%s", input]));
    ci::write(&root, recipe);
    ci::invoke(&root, &["plan"], true);
    let data = ci::invoke(&root, &["run"], false);
    assert!(
        data["steps"][0].to_string().contains("read-only fixture"),
        "{data}"
    );
    assert_eq!(data["steps"][1]["blocked_by"], "integration");
    assert!(!root.join("builds").exists());
    assert!(!root.join("without").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn changes_to_the_backing_input_block_further_private_copies() {
    let home = workspace();
    let root = home.path().join("repo");
    let mut recipe = mix();
    let step = &mut recipe["steps"][0];
    step["scratch_mib"] = json!(2);
    let suite = &mut step["suite"];
    suite["fixture"]["scratch"] = json!(true);
    suite["max_parallelism"] = json!(1);
    suite["cases"][1]["estimate_ms"] = json!(500);
    suite["cases"][1]["argv"] = json!([
        "sh",
        "-ec",
        r#"
        chmod 600 "$AOS_FIXTURE"; echo corrupt > "$AOS_FIXTURE"
        echo original > "$AOS_FIXTURE"; chmod 400 "$AOS_FIXTURE"; touch changed"#
    ]);
    ci::write(&root, recipe);
    let data = ci::with_cache(
        &root,
        &home.path().join("cache"),
        &["run", "--fresh"],
        false,
    );
    assert!(root.join("changed").is_file());
    assert!(
        data["steps"][0]
            .to_string()
            .contains("read-only fixture changed"),
        "{data}"
    );
    assert_eq!(data["steps"][1]["blocked_by"], "integration");
    assert!(!root.join("path-0").exists() && !root.join("path-4").exists());
    assert!(!root.join("complete").exists());
}
