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
