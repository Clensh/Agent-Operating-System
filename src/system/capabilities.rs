//! Describe the current account without invoking project or vendor binaries.
//! Keep environment variables, credential locations and arbitrary PATH entries private.
use super::{Paths, slots};
use crate::{
    VERSION,
    jobs::{CHECKS, ProjectChecks, Task},
};
use serde_json::{Value, json};
use std::{env, os::unix::fs::PermissionsExt, path::Path};

const GROUPS: &[(&str, &str)] = &[
    ("source", "git git-lfs gh rg fd fzf bat ctags diff patch"),
    (
        "data",
        "jq yq sqlite3 xmllint xmlstarlet pdftotext tesseract file",
    ),
    (
        "build",
        "make cmake ninja pkg-config cc gcc g++ clang clang++ clang-format gdb",
    ),
    (
        "analysis",
        "rust-analyzer cargo-clippy clangd gopls pylsp shellcheck shfmt swift-format sourcekit-lsp",
    ),
    (
        "languages",
        "rustc cargo rustfmt python python3 uv pip pytest go gofmt node node24 npm npx pnpm yarn bun deno tsc esbuild java javac mvn gradle kotlinc dotnet ruby bundle rake php composer phpunit lua perl prove swift swiftc zig elixir mix",
    ),
    (
        "shell",
        "bash zsh tmux curl wget rsync tar zip unzip zstd ssh scp",
    ),
    (
        "workspace",
        "aos t3 codex claude firefox-esr xdotool wmctrl maim",
    ),
];

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// Open each directory for one pass. A long PATH or a low descriptor
// limit still needs at most one handle. Keep only the fixed tool names.
fn available(path: &std::ffi::OsStr) -> std::collections::HashSet<&'static str> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, statat};
    use std::sync::LazyLock;
    static NAMES: LazyLock<Vec<&str>> = LazyLock::new(|| {
        let mut names: Vec<_> = GROUPS
            .iter()
            .flat_map(|(_, group)| group.split_ascii_whitespace())
            .chain(CHECKS.iter().map(|c| c.command))
            .chain(["ctest"])
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    });
    let mut missing = NAMES.clone();
    let mut present = std::collections::HashSet::with_capacity(missing.len());
    for dir in env::split_paths(path).filter(|p| p.is_absolute()).take(64) {
        #[cfg(target_os = "linux")]
        let access = OFlags::PATH;
        #[cfg(not(target_os = "linux"))]
        let access = OFlags::RDONLY;
        let handle = match open(
            &dir,
            access | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(fd) => Some(fd),
            Err(rustix::io::Errno::NOENT | rustix::io::Errno::NOTDIR) => continue,
            // A directory can be searchable without being readable.
            Err(_) => None,
        };
        // statat can succeed where the full PATH entry used by a launcher
        // is too long. Match the ordinary pathname check at that boundary.
        let prefix = dir.as_os_str().as_encoded_bytes();
        let limit = (libc::PATH_MAX as usize)
            .saturating_sub(prefix.len() + usize::from(!prefix.ends_with(b"/")));
        missing.retain(|&name| {
            let found = match &handle {
                Some(fd) if name.len() < limit => {
                    statat(fd, name, AtFlags::empty()).is_ok_and(|s| {
                        FileType::from_raw_mode(s.st_mode) == FileType::RegularFile
                            && s.st_mode & 0o111 != 0
                    })
                }
                _ => executable(&dir.join(name)),
            };
            if found {
                present.insert(name);
            }
            !found
        });
        if missing.is_empty() {
            break;
        }
    }
    present
}

pub fn capabilities(root: &Path) -> Value {
    super::Planning::sample(root).capabilities(root)
}

impl super::Planning {
    pub(crate) fn capabilities(self, root: &Path) -> Value {
        let found = available(&env::var_os("PATH").unwrap_or_default());
        let installed = |name: &str| found.contains(name);
        let mut commands = json!({});
        for (group, names) in GROUPS {
            commands[group] = json!(
                names
                    .split_whitespace()
                    .filter(|n| installed(n))
                    .collect::<Vec<_>>()
            );
        }
        let project = ProjectChecks::new(root);
        let Self {
            worker: metrics,
            local,
        } = self;
        let venv = root.join(".venv/bin");
        let python = executable(&venv.join("python"));
        let checks: Vec<_> = CHECKS
            .iter()
            .map(|check| {
                let present = match check.task {
                    Task::TestPython => python || installed("python3"),
                    Task::TestPytest if python => executable(&venv.join("pytest")),
                    Task::TestCmake => installed("cmake") && installed("ctest"),
                    _ => installed(check.command),
                };
                let delay = if Task::SCRIPTS.contains(&check.task) {
                    metrics.script_restriction()
                } else {
                    metrics.restriction()
                };
                json!({
                    "resource_hold": delay,
                    "task": check.name,
                    "runner": check.name.trim_start_matches("test_"),
                    "label": check.label,
                    "requires": check.command,
                    "installed": present,
                    "detected": project.detects(check)
                })
            })
            .collect();
        let paths = Paths::from_env();
        let mode = paths.mode();
        json!({
            "roles":mode,
            "github":{"check":"aos github status","login":"aos github login","import":"aos github clone OWNER/REPO [NAME]"},
            "ci":{"enabled":mode.ci,"configured":root.join(".aos/ci.json").is_file(),
                "resource_hold":metrics.ci_restriction(),
                "preview":"aos ci plan","execute":"aos ci run","queue":"aos check ci","prepare":"aos ci prime --patch",
                "select":"aos ci plan --base REF","create":"aos ci init [--scratch-mib N] [--toolchain node24] [RUNNER ...]",
                "capacity_wait":"Top-level capacity_wait_ms (0–30000, default 0) lets CI wait for temporary headroom before any step. It consumes graph time. Preview is immediate. After launch, steps and groups share up to two seconds of resource rechecks. See recovery_wait_ms.",
                "node_compile_cache":"Optional on one trusted argv step with scratch_mib. Use fresh private V8 bytecode storage shared by children of this command only. Leave off for coverage or instrumentation.",
                "timeout_ms":"CI graphs default to one hour. Set an explicit graph deadline up to 14400000 ms (four hours) for long suites. Step and group deadlines can only shorten it. Framework timeouts are unchanged.",
                "browsers":"Explicit trusted terminal only. Run aos ci browsers chromium webkit (or firefox) before a long Playwright run. Add chromium-full if the project uses chromium.executablePath(). Loads the project dependency. Probes each requested engine headless on an offline page without installing it. A failure exits nonzero. Planning never loads project code.",
                "toolchain":"Optional node24 on test steps selects the installed Node 24, npm and npx for the whole step. Install dependencies with the same runtime using aos with node24 -- npm ci. Default PATH is unchanged.",
                "worker_pool":"For one argv command set worker_pool with max (1 to 64) and worker_mib. Supply env for a project *_WORKERS variable or omit env and put @workers once in argv as an argument or a flag like --jobs=@workers. Confirm the runner accepts the setting. Set memory_mib for the parent and first worker. Each extra worker costs worker_mib and one CPU by default. For measured waits set worker_millicores (250 to 1000). Use worker_tasks for peak threads and processes per worker. Include the parent or charge it once with coordinator_tasks. For independent waiting tests on Linux use adaptive true, worker_tasks and no fixed worker_millicores. A successful full run can earn 500 millicores per worker. Strong gains with spare CPU can earn 250. Between 500 and 999 millicores an eligible wait can earn a two-worker trial sharing the quota. Compare worker_limits in the plan with worker_pool.workers, limited_by and learned_worker_millicores on each step. Check identities and CPU cost. Keep a safe max. --fresh bypasses learning. For sequential phases env accepts up to eight names sharing one size or a list of name and max objects for separate ceilings. For separate ceilings leave adaptive off. Set the largest worker_mib and worker_tasks on the pool. Each phase may lower either estimate. Include persistent children in fixed costs. Check phase_workers, memory_limited_phases and task_limited_phases. Give overlapping pools separate steps.",
                "report":"A single argv test step may request one of suites.reports. Requires a successful exit and a positive reported_tests value. A step or suite group with stable counts can set report to an object with format and expected. Vitest and JUnit accept listed totals. Only Vitest takes files. JUnit also accepts inventory_sha256.",
                "scratch":"Use only for disposable temporary data. Never for durability tests. Check the actual backend in steps[].scratch.",
                "sdk":"aos ci sdk locates the Linux C ABI and checks.node, checks.typescript and checks.python for serialized JSON or records. Use assertEqual or assert_equal and close each reference. JSON keeps exact number tokens and rejects duplicate keys. C callers use --json-library with aos_json.h or --records-library with aos_records.h. Require zero per check.",
                "reduce":"aos ci reduce OP[,OP...] COUNT MAX_MIB accepts 1–32 checks in order. Choose sum, xor, or, and, min, max, count=BYTE or a range search. Send COUNT buffers prefixed by a 4-byte big-endian size. Require ID and one result per check, close stdin and verify exit status. These calculations cannot prove equality.",
                "byte_search":"Use aos ci reduce with first-in=LO..HI, first-out=LO..HI, last-in=LO..HI or last-out=LO..HI. The range is inclusive. One-based position or 0 if absent. For in-process checks read byte_search from aos ci sdk.",
                "byte_set":"Combine decimal bytes and inclusive ranges with + in first-in, first-out, last-in, last-out, count-in and count-out. Overlapping terms count once. Example count-in=9..13+32 for ASCII whitespace. Use byte_set from aos ci sdk for the 32-byte mask ABI. In JS, TS and Python, batch accepts the same syntax.",
                "native_bytes":"On Linux, use aos ci exec --native-bytes -- node --test packets.test.mts or set native_bytes on a test step. Check native_bytes.sdk and native_bytes.node_preloads with --plan. The SDK path is in AOS_BYTES_SDK. Only direct node or nodejs calls and the node runner request a preload for eligible Uint8Array reductions, every, some, find, findLast and index searches in JS and TS. Byte comparisons accept decimal, hexadecimal or binary literals on either side of the byte, !(condition) and left-hand fields like (b & 0xC0) === 0x80. Count with a zero seed, for example bytes.reduce((n, b) => b < 32 ? n + 1 : n, 0). Use only with fully initialized private buffers, no concurrent writers or instrumentation. Check require(process.env.AOS_BYTES_SDK + '/preload.cjs').stats(). Python has optional local imports from aos_bytes. The C symbol is aos_reduce_bytes_v1. For several checks on one buffer use batch in JS, TS or Python. See byte_batch and byte_program in aos ci sdk for C calls. aos_check_many_v1 mixes up to 32 numeric, range and set checks.",
                "assert_records":"aos ci assert-records COUNT MAX_MIB [--nul] reuses an unordered reference for COUNT checks. Prefix each input with a 4-byte unsigned big-endian size. Require ready 1 and every ok N line, close stdin and check exit status. Terminate every record with LF or --nul. Preserve duplicate counts. Use max_mib 1–16.",
                "assert_json":"aos ci assert-json COUNT MAX_MIB [--sequence] reads a reference and COUNT documents on stdin. With --sequence supply an array of COUNT expected values. Prefix each with its 4-byte unsigned big-endian size. Require ready 1 and every ok N line, close stdin and check exit status.",
                "suites":Self::suite_options()},
            "version": VERSION, "commands": commands, "checks":checks, "build_slots":if mode.ci {slots(&metrics)}else{0}, "local":local,
            "read_tools":crate::tools::descriptions().map(|(name,_)|name).collect::<Vec<_>>(),
            "desktop":paths.desktop_state(), "queue":mode.ci && paths.run.join("wakeup.sock").exists(),
            "maintenance": paths.draining(),
            "updates": paths.update_details().ok(),
            "usage":"aos guide for examples. Discover schemas with aos tools TOOL. Pass JSON to aos call TOOL or batch independent reads. Preview commands and edits with plan_commands and preview_edits. Use ci_plan to inspect a trusted pipeline before execution. Use the approved terminal for aos inspect (language server, --wait-index for Swift cross-file references), run, edit, patch, check, ci, github, desktop and browser. Detected checks are file hints. Dependencies and test coverage still need verification."
        })
    }

    fn suite_options() -> Value {
        json!({
            "inputs":["cases","discover"],"commands":["runner","argv"],
            "reports":["libtest","unittest","tap","pytest","vitest","junit"],"max_groups":4096,
            "junit":"For one UTF-8 JUnit XML file per argv, pass exactly one @junit or --output=@junit using the runner's flag. Up to 8 MiB and 65536 cases. Counts passes. Check junit.listed, skipped, disabled, timed, case_us, p50_us, p95_us, slowest_us and inventory_sha256. Pin the digest with format and expected to require the same cases and outcomes including duplicates.",
            "vitest":"Use one vitest run with the default terminal summary per group. Requires complete test and file totals and counts passes only. A single argv step shows provisional file counts while running and vitest_partial if interrupted after file reports.",
            "pytest":"Use one pytest -q --color=no invocation per group. The final stdout line must report passes.",
            "threads":"One thread per case, including OpenBLAS, BLIS, MKL, NumExpr and Polars hints. Test parallel behavior in a separate step with the required threads.",
            "memory":"case_memory_mib","disposable":"scratch_mib",
            "group_memory":"Optional memory_mib overrides case_memory_mib per group in static or discovered lists. Include descendants. Linux peak_rss_kib measures the largest process. peak_group_mib sums concurrent reservations including stream buffers.",
            "spread_cpus":"Opt in only for independent, single-threaded groups. Linux can narrow each group's CPU mask. cpu_hints counts assignments even if the kernel refuses.",
            "fixture":"Provide max_mib and exactly one of argv or path relative to the step. The default gives each group a fresh writable copy via AOS_FIXTURE.",
            "fixture_access":["private","read_only","none","expect_stdout","expect_lines","expect_nul","expect_json"],
            "expect_bytes":"Case option for one argv without a reporter or fixture comparison. Provide length in bytes (0 to 16 MiB), ops as in aos ci reduce, and equals with one unsigned integer per operation. Checks the complete length and the declared properties. Use expect_stdout for equality.",
            "expect_stdout":"Use one argv without a reporter to compare stdout to the fixture. The result gives byte counts and the first difference (one-based). Only stderr is logged.",
            "expect_json":"Use one argv without a reporter for one UTF-8 document. Ignore whitespace and object member order. Array order and number spelling must match, duplicate keys fail. Use max_mib 1–16. Check json_check in the static plan.",
            "unordered":"Only where order is irrelevant, use expect_lines (LF) or expect_nul (NUL) with one argv and no reporter. Every record must end with the separator. Bytes and duplicate counts must match. Check record_check in the static plan for memory costs.",
            "timing":"Read steps[].suite.results for group elapsed_us and optional cpu_us. Compare discovery, setup and execution separately. For completed suites with multiple groups compare suite.schedule.execution_us to suite.lower_bound_us holding measured durations fixed. The order can prioritize groups constrained by memory or private copies when estimates are complete.",
            "overlap":"Adaptive Linux suites can pair a previously waiting group with a busy group. See suite.paired. Use --fresh to ignore history."
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn tools_from_absolute_search_paths_follow_upgrades_without_running_them() {
        let home = tempfile::tempdir().unwrap();
        let base = home.path();
        let install = base.join("tools folder");
        fs::create_dir(&install).unwrap();
        let put = |name: &str| {
            let path = install.join(name);
            fs::write(&path, "#!/bin/sh\nexit 42\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        };
        put("rustc");
        put("ctest");
        fs::create_dir(install.join("php")).unwrap();
        fs::write(install.join("node"), "data").unwrap();
        symlink("rustc", install.join("cargo")).unwrap();
        symlink("missing", install.join("swift")).unwrap();
        let p = env::join_paths([base.join("unknown"), install.clone(), install.clone()]).unwrap();
        let found = available(&p);
        assert!(found.contains("cargo") && found.contains("rustc") && found.contains("ctest"));
        for other in ["php", "node", "swift"] {
            assert!(!found.contains(other));
        }
        // The directory alone can be opened even though execve cannot
        // accept a particular command's full pathname.
        let limit = libc::PATH_MAX as usize;
        let padded = format!(
            "{}{}",
            "/".repeat(limit - 4 - install.as_os_str().len()),
            install.display()
        );
        let target = Path::new(&padded).join("rustc");
        assert_eq!(
            available(padded.as_ref()).contains("rustc"),
            executable(&target)
        );
        fs::remove_file(install.join("rustc")).unwrap();
        put("node");
        let next = available(&p);
        assert!(next.contains("node") && !next.contains("rustc") && !next.contains("cargo"));
        assert!(available(std::ffi::OsStr::new("tools folder:.:")).is_empty());
    }
}
