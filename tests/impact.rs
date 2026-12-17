mod support;
use agent_os::tools::Toolset;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path};

fn repo(root: &Path, files: &[(&str, &str)]) -> Toolset {
    support::git(root, &["init", "-q"]);
    for (name, body) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    Toolset::new(root.to_owned())
}

fn deps(t: &mut Toolset, path: &str) -> Vec<String> {
    let reply = t.call("file_dependencies", &json!({"path":path})).unwrap();
    reply["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|link| link["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn static_imports_reach_tests_across_a_cycle_with_one_explanation_per_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = repo(
        dir.path(),
        &[
            ("src/core.ts", "import './api';\nexport const f=1;"),
            (
                "src/api/index.ts",
                "// import './nope';\nexport {f} from '../core.js';",
            ),
            ("src/view.tsx", "const x=require('./api');"),
            ("tests/view.spec.ts", "import '../src/view';"),
            ("src/elsewhere.ts", "const x=import(someVariable);"),
        ],
    );
    let ask = |depth| json!({"path":"src/core.ts","depth":depth});
    let direct = t.call("change_impact", &ask(1)).unwrap();
    assert_eq!(direct["importers"].as_array().unwrap().len(), 1);
    assert_eq!(direct["importers"][0]["line"], 2);
    assert_eq!(direct["unresolved"], 1);
    let full = t.call("change_impact", &ask(4)).unwrap();
    let rows = full["importers"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["via"], "src/api/index.ts");
    assert_eq!(rows[2]["distance"], 3);
    assert_eq!(full["test_candidates"], json!(["tests/view.spec.ts"]));
    let limited = t
        .call(
            "change_impact",
            &json!({"path":"src/core.ts","depth":4,"directory":"src","limit":1}),
        )
        .unwrap();
    assert_eq!(limited["omitted"], 1);
    assert_eq!(limited["truncated"], true);
    assert!(t.call("change_impact", &ask(5)).is_err());
    let mut stale = ask(1);
    stale["expected_sha256"] = full["sha256"].clone();
    fs::write(dir.path().join("src/core.ts"), "different").unwrap();
    assert!(t.call("change_impact", &stale).is_err());
}

#[test]
fn resolves_local_language_forms_without_executing_repository_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut tools = repo(
        dir.path(),
        &[
            ("src/lib.rs", "pub mod model;\nmod jobs;"),
            ("src/jobs.rs", "use super::{model, safety as gate};"),
            (
                "src/model/mod.rs",
                "pub(crate) mod row;\nuse crate::jobs::new;",
            ),
            ("src/model/row.rs", "use super::Thing;"),
            ("src/safety.rs", ""),
            (
                "src/pkg/main.py",
                "from . import core as c\nfrom pkg.util import helper",
            ),
            ("src/pkg/core.py", ""),
            ("src/pkg/util.py", ""),
            ("test/source.cc", "#include <a.h>\n#include \"../shared.h\""),
            ("include/a.h", ""),
            ("shared.h", ""),
            ("runner.rb", "require_relative 'src/item'"),
            ("src/item.rb", ""),
            ("main.zig", "const x = @import(\"vendor/x.zig\");"),
            ("vendor/x.zig", ""),
            ("www/main.css", "@import 'colors';"),
            ("www/colors.css", ""),
            ("index.php", "require_once 'lib.php';"),
            ("lib.php", ""),
        ],
    );
    for (path, expected) in [
        ("src/lib.rs", vec!["src/model/mod.rs", "src/jobs.rs"]),
        ("src/jobs.rs", vec!["src/model/mod.rs", "src/safety.rs"]),
        ("src/model/mod.rs", vec!["src/model/row.rs", "src/jobs.rs"]),
        ("src/model/row.rs", vec!["src/model/mod.rs"]),
        (
            "src/pkg/main.py",
            vec!["src/pkg/core.py", "src/pkg/util.py"],
        ),
        ("test/source.cc", vec!["include/a.h", "shared.h"]),
        ("runner.rb", vec!["src/item.rb"]),
        ("main.zig", vec!["vendor/x.zig"]),
        ("www/main.css", vec!["www/colors.css"]),
        ("index.php", vec!["lib.php"]),
    ] {
        assert_eq!(deps(&mut tools, path), expected, "{path}");
    }
}

#[test]
fn hidden_external_or_linked_dependees_do_not_become_read_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut tools = repo(
        root,
        &[
            (
                "index.js",
                "import './link';\nimport './.env';\nimport '../external.js';\nimport './ignored';",
            ),
            (".env", "secret"),
            ("ignored.js", "blocked"),
            (".gitignore", "ignored.js"),
            ("note.txt", ""),
        ],
    );
    symlink(".env", root.join("link.js")).unwrap();
    let results = tools
        .call("file_dependencies", &json!({"path":"index.js"}))
        .unwrap();
    assert_eq!(results["links"], json!([]));
    assert_eq!(results["skipped"], 1);
    assert_eq!(results["partial"], true);
    assert!(!results.to_string().contains(".env"));
    let unsupported: Value = tools
        .call("file_dependencies", &json!({"path":"note.txt"}))
        .unwrap();
    assert_eq!(unsupported["supported"], false);
    assert_eq!(unsupported["partial"], true);
}

#[test]
fn batch_impact_shares_only_the_requested_scope_and_preserves_each_guard() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = repo(
        dir.path(),
        &[
            ("src/core.ts", "export const x = 1"),
            ("src/api.ts", "import './core'"),
            ("src/site.ts", "import './core'\nimport './api'"),
            ("tests/api.ts", "import '../src/api'"),
        ],
    );
    let digest = t
        .call("file_context", &json!({"path":"src/api.ts"}))
        .unwrap()["sha256"]
        .clone();
    let queries = [
        json!({"path":"src/core.ts","limit":1}),
        json!({"path":"src/api.ts","expected_sha256":digest}),
        json!({"path":"src/site.ts","depth":1}),
        json!({"path":"src/api.ts","directory":"src"}),
        json!({"path":"src/api.ts","expected_sha256":"stale"}),
        json!({"path":"src/core.ts","depth":8}),
        json!({"path":"../outside.ts"}),
        json!({"path":"src/site.ts","directory":"../bad"}),
    ];
    let calls: Vec<_> = queries
        .iter()
        .map(|q| json!({"tool":"change_impact","arguments":q}))
        .collect();
    let batch = json!({"calls":calls});
    let results = t.call("batch", &batch).unwrap();
    assert_eq!(results["scans_saved"], 2);
    for (i, q) in queries.iter().enumerate() {
        let row = &results["results"][i];
        let single = t.call("change_impact", q);
        if i < 4 {
            assert_eq!(single.unwrap(), row["result"]);
        } else {
            assert_eq!(
                single.unwrap_err().to_string(),
                row["error"].as_str().unwrap()
            );
        }
    }
    fs::write(dir.path().join("src/api.ts"), "export const y = 2").unwrap();
    let updated = t.call("batch", &batch).unwrap();
    assert_eq!(updated["scans_saved"], 1);
    assert!(updated["results"][1]["error"].is_string());
    assert_eq!(
        updated["results"][0]["result"]["importers"][0]["path"],
        "src/site.ts"
    );
}

#[test]
fn ambiguous_extensions_follow_language_priority_even_across_large_prefix_groups() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = repo(
        dir.path(),
        &[
            (
                "src/consumer.ts",
                "import './lib';\nimport './self';\nimport './components';\nimport './other';",
            ),
            ("src/lib.ts", ""),
            ("src/lib.js", ""),
            ("src/lib.tsx", ""),
            ("src/self.ts", "import './self';"),
            ("src/self.tsx", ""),
            ("src/components/index.ts", ""),
            ("src/components/index.js", ""),
            ("src/other.tsx", ""),
        ],
    );
    for n in 0..28 {
        fs::write(dir.path().join(format!("src/lib-{n}.ts")), "").unwrap();
    }
    assert_eq!(
        deps(&mut t, "src/consumer.ts"),
        [
            "src/lib.ts",
            "src/self.ts",
            "src/components/index.ts",
            "src/other.tsx"
        ]
    );
    assert_eq!(deps(&mut t, "src/self.ts"), ["src/self.tsx"]);
}

#[test]
fn batch_uses_the_planners_graph_only_after_the_git_observation_and_only_at_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut t = repo(
        root,
        &[
            ("src/core.ts", "export const entry = 1"),
            ("tests/unit.test.ts", "import '../src/core'"),
        ],
    );
    support::git(root, &["add", "."]);
    support::git(root, &["commit", "-qm", "base"]);
    let query = json!({"calls":[
        {"tool":"change_impact","arguments":{"path":"src/core.ts"}},
        {"tool":"verification_plan","arguments":{"limit":1}},
        {"tool":"change_impact","arguments":{"path":"src/core.ts","directory":"src"}}
    ]});
    for changed in [false, true] {
        if changed {
            fs::write(root.join("src/core.ts"), "export const entry = 2").unwrap();
        }
        let result = t.call("batch", &query).unwrap();
        assert_eq!(result["scans_saved"], u8::from(changed));
        for (i, c) in query["calls"].as_array().unwrap().iter().enumerate() {
            let item = t
                .call(c["tool"].as_str().unwrap(), &c["arguments"])
                .unwrap();
            assert_eq!(result["results"][i]["result"], item);
        }
        assert_eq!(
            result["results"][0]["result"]["importers"][0]["path"],
            "tests/unit.test.ts"
        );
        assert_eq!(result["results"][2]["result"]["importers"], json!([]));
    }
}

#[test]
fn explicit_modules_win_before_extension_fallbacks_and_index_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = repo(
        dir.path(),
        &[
            (
                "lib/main.ts",
                "import './x';\nimport './y.js';\nimport './z.js';\nimport './folder';\nimport './main';\nimport './a/b/../item';\nimport '../lib/x';\nimport './x:unsafe';\nimport '../../escape';",
            ),
            ("lib/x", ""),
            ("lib/x.ts", ""),
            ("lib/y.js", ""),
            ("lib/y.ts", ""),
            ("lib/y0.js", ""),
            ("lib/z.ts", ""),
            ("lib/z.tsx", ""),
            ("lib/z0.ts", ""),
            ("lib/folder/index.tsx", ""),
            ("lib/folder/index.js", ""),
            ("lib/main.js", ""),
            ("lib/a/item.ts", ""),
            ("escape.ts", ""),
        ],
    );
    assert_eq!(
        deps(&mut t, "lib/main.ts"),
        [
            "lib/x",
            "lib/y.js",
            "lib/z.ts",
            "lib/folder/index.tsx",
            "lib/main.js",
            "lib/a/item.ts",
            "lib/x"
        ]
    );
}

#[test]
fn repeated_impact_checks_reopen_importers_with_the_same_length_and_mtime() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut t = repo(
        root,
        &[
            ("a.ts", ""),
            ("b.ts", ""),
            ("lib/watch.ts", "import '../a';"),
            ("lib/same.ts", "import '../b';"),
        ],
    );
    let ask = |t: &mut Toolset, sub: &str| {
        let v = t
            .call("change_impact", &json!({"path":"a.ts","directory":sub}))
            .unwrap();
        v["importers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["path"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let path = root.join("lib/watch.ts");
    let stamp = path.metadata().unwrap().modified().unwrap();
    assert_eq!(ask(&mut t, ""), ["lib/watch.ts"]);
    assert_eq!(ask(&mut t, "lib"), ["lib/watch.ts"]);
    fs::write(&path, "import '../b';").unwrap();
    fs::File::open(&path).unwrap().set_modified(stamp).unwrap();
    assert!(ask(&mut t, "").is_empty());
    assert!(ask(&mut t, "lib").is_empty());
    fs::write(&path, "import '../a';").unwrap();
    assert_eq!(ask(&mut t, ""), ["lib/watch.ts"]);
    fs::write(&path, b"import '../a';\0").unwrap();
    assert!(ask(&mut t, "").is_empty());
    fs::remove_file(&path).unwrap();
    fs::write(root.join("lib/plain.txt"), "import '../a';").unwrap();
    symlink("plain.txt", &path).unwrap();
    assert!(ask(&mut t, "").is_empty());
}
