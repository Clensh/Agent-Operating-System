use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn probe(dir: &Path, names: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(dir)
        .env_remove("NODE_PATH")
        .env_remove("NODE_OPTIONS")
        .env("HOME", dir)
        .env("AOS_CONFIG", dir.join("config"))
        .env("PLAYWRIGHT_BROWSERS_PATH", dir.join("empty"))
        .args(["ci", "browsers"])
        .args(names)
        .output()
        .unwrap()
}

#[test]
fn browser_probe_validates_before_loading_and_never_switches_a_broken_driver() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A package can be present with a broken dependency. Silently using
    // another installed driver would test the wrong browser revision.
    for (name, code) in [
        (
            "playwright",
            "require('node:fs').writeFileSync('loaded','');require('./missing');",
        ),
        (
            "playwright-core",
            "require('node:fs').writeFileSync('fallback','');",
        ),
    ] {
        let path = root.join("node_modules").join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("index.js"), code).unwrap();
    }
    for invalid in [&[][..], &["chromium", "chromium"], &["webkit", "--install"]] {
        let output = probe(root, invalid);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("aos ci browsers"));
        assert!(!root.join("loaded").exists());
    }
    let output = probe(root, &["chromium", "webkit"]);
    assert!(!output.status.success());
    assert!(root.join("loaded").exists(), "{output:?}");
    assert!(!root.join("fallback").exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"],
        "driver_load_failed"
    );
    assert!(!root.join("empty").exists());
}

#[test]
fn the_headless_shell_and_full_chromium_are_independent_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let driver = root.join("node_modules/playwright");
    fs::create_dir_all(&driver).unwrap();
    fs::write(driver.join("package.json"), r#"{"version":"1.0.0"}"#).unwrap();
    // Projects can use both Playwright's headless shell and the full
    // chromium.executablePath(). An install can have just the shell.
    fs::write(
        driver.join("index.js"),
        r#"
        exports.chromium = {
            executablePath() { return '/missing/chrome'; },
            async launch(options) {
                if (options.executablePath === '/missing/chrome')
                    throw new Error("Executable doesn't exist at /missing/chrome");
                if (!options.headless || options.executablePath) throw new Error();
                return {
                    version: () => 'shell',
                    async newPage({offline}) { return {setContent() {}, evaluate: () => offline}; },
                    close() { require('node:fs').writeFileSync('closed', ''); }
                };
            }
        };
    "#,
    )
    .unwrap();
    let out = probe(root, &["chromium", "chromium-full"]);
    assert!(!out.status.success());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let browsers = &result["browsers"];
    assert_eq!(browsers[0]["version"], "shell");
    assert_eq!(browsers[0]["ok"], true);
    assert!(root.join("closed").exists());
    assert_eq!(browsers[1]["engine"], "chromium-full");
    assert_eq!(browsers[1]["error"], "missing_browser");
    assert_eq!(result["ok"], false);
}
