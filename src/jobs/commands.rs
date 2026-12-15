//! Only explicit verification tasks become processes. Keep user-supplied
//! project names out of argument lists and cap compiler parallelism.
use super::{ProjectChecks, Task};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use tokio::process::Command;

pub(crate) fn plan(
    task: Task,
    root: &Path,
    slots: usize,
    check_program: impl Fn(&'static str) -> Command,
) -> Result<Vec<Command>> {
    let git = |args: &[&str]| {
        let mut cmd = Command::from(crate::project::inspection(root));
        cmd.args(args);
        cmd
    };
    let slots = slots.min(crate::system::build_cap()).max(1).to_string();
    let project = ProjectChecks::new(root);
    let check = |args: &[&str]| {
        let spec = task.check().context("unknown runner")?;
        ensure!(
            project.detects(spec),
            "No matching project files for {}",
            spec.label
        );
        let mut cmd = check_program(spec.command);
        cmd.args(args).env("CI", "true");
        Ok::<_, anyhow::Error>(cmd)
    };
    Ok(match task {
        Task::CheckDiff => vec![
            git(&["diff", "--check", "--no-ext-diff", "--no-textconv", "--"]),
            git(&[
                "diff",
                "--check",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--",
            ]),
        ],
        Task::VerifyGit => vec![git(&[
            "fsck",
            "--no-dangling",
            "--connectivity-only",
            "--no-progress",
        ])],
        Task::TestRust => {
            ensure!(
                root.join("Cargo.toml").is_file() && root.join("Cargo.lock").is_file(),
                "Rust tests require Cargo.toml and Cargo.lock"
            );
            let mut cmd = Command::new("cargo");
            cmd.args(["test", "--locked", "--quiet", "--jobs", &slots])
                .env("RUST_TEST_THREADS", &slots)
                .env("CARGO_TERM_COLOR", "never");
            vec![cmd]
        }
        Task::TestPython | Task::TestPytest => {
            let local = root.join(".venv/bin/python");
            let mut cmd = if local.is_file() {
                Command::new(local)
            } else {
                Command::new("python3")
            };
            if task == Task::TestPytest {
                cmd.args(["-B", "-m", "pytest", "-q", "-p", "no:cacheprovider"]);
            } else {
                cmd.args(["-B", "-m", "unittest", "discover"]);
                if project.python_tests() {
                    cmd.args(["-s", "tests"]);
                }
            }
            vec![cmd]
        }
        Task::TestNpm => {
            ensure!(
                root.join("package.json").is_file(),
                "npm tests require package.json"
            );
            let mut cmd = Command::new("npm");
            cmd.args(["--offline", "test"])
                .env("CI", "true")
                .env("npm_config_update_notifier", "false")
                .env("npm_config_jobs", &slots);
            vec![cmd]
        }
        Task::TestNode => vec![check(&[
            "--test",
            "--test-reporter=tap",
            &format!("--test-concurrency={slots}"),
        ])?],
        Task::TestTypescript => {
            let mut cmd = check(&[
                "--noEmit",
                "--pretty",
                "false",
                "--project",
                "tsconfig.json",
            ])?;
            cmd.env("GOMAXPROCS", &slots);
            vec![cmd]
        }
        Task::TestGo => {
            // Reuse compiled objects, but always execute tests on verification.
            let mut cmd = check(&["test", "-count=1", "-timeout=60m", "-p", &slots, "./..."])?;
            cmd.env("GOTOOLCHAIN", "local")
                .env("GOPROXY", "off")
                .env("GOMAXPROCS", &slots);
            vec![cmd]
        }
        Task::TestCmake => {
            let mut test = Command::new("ctest");
            test.args([
                "--test-dir",
                "build",
                "--no-tests=error",
                "--output-on-failure",
                "-j",
                &slots,
            ]);
            vec![
                check(&["-S", ".", "-B", "build"])?,
                check(&["--build", "build", "--parallel", &slots])?,
                test,
            ]
        }
        Task::TestDotnet => {
            let mut cmd = check(&[
                "test",
                "--no-restore",
                "--nologo",
                &format!("-maxcpucount:{slots}"),
            ])?;
            cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
                .env("DOTNET_PROCESSOR_COUNT", &slots);
            vec![cmd]
        }
        Task::TestMaven => {
            let mut cmd = check(&["--offline", "--batch-mode", "-DfailIfNoTests=true", "test"])?;
            cmd.env("MAVEN_OPTS", format!("-XX:ActiveProcessorCount={slots}"));
            vec![cmd]
        }
        Task::TestRuby => vec![check(&["test"])?],
        Task::TestPhp => {
            if root.join("vendor/bin/phpunit").is_file() {
                vec![check(&["vendor/bin/phpunit", "--do-not-cache-result"])?]
            } else {
                ensure!(
                    task.check().is_some_and(|c| project.detects(c)),
                    "PHPUnit needs a configuration or vendor/bin/phpunit"
                );
                let mut cmd = Command::new("phpunit");
                cmd.arg("--do-not-cache-result");
                vec![cmd]
            }
        }
        Task::TestSwift => vec![check(&[
            "test",
            "--disable-automatic-resolution",
            "--jobs",
            &slots,
        ])?],
        Task::TestZig => vec![check(&[
            "build",
            "test",
            &format!("-j{slots}"),
            "--summary",
            "all",
            "--color",
            "off",
        ])?],
        Task::TestElixir => {
            let mut cmd = check(&["test", "--max-cases", &slots])?;
            cmd.env("MIX_ENV", "test")
                .env("HEX_OFFLINE", "1")
                .env("ERL_FLAGS", format!("+S {slots}"));
            vec![cmd]
        }
        Task::TestMake => vec![check(&["-f", "Makefile", "-j", &slots, "test"])?],
        Task::TestPerl => vec![check(&["-r", "-j", &slots, "t"])?],
        Task::TestLua => vec![check(&["tests/run.lua"])?],
        Task::TestBash => {
            let mut cmd = check(&["--noprofile", "--norc", "tests/run.sh"])?;
            cmd.env_remove("BASH_ENV");
            vec![cmd]
        }
        Task::Ci => bail!("CI is executed by the pipeline scheduler"),
        Task::Unsupported => bail!("This check requires a different Agent OS release."),
        Task::Map => {
            let mut cmd = Command::new(std::env::current_exe()?.with_file_name("aos"));
            cmd.arg("map");
            vec![cmd]
        }
    })
}
