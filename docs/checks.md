# Verify work from the console or a terminal

In **Projects**, choose a trusted checkout, pick a check and press **Run**. Use **Jobs** to follow it later. The same queue is available from the terminal at the root of a Git repository directly under `~/Projects`. The worker can run independent projects concurrently. It serializes jobs for one checkout. A CI job reserves the worker and schedules its steps internally. T3 can keep working independently. Run `aos capabilities` in a checkout for the installed tools and detected project files. All 19 native runners ship with the system. The [CI manifest](ci.md) can also invoke other installed tools. Projects still supply their own dependencies and tests.

| Terminal command | What runs |
| --- | --- |
| `aos check ci` | Verify a full pipeline against the current Git fingerprint. |
| `aos check map` | Build a project map with the installed command-line tools. |
| `aos check diff` | Run Git's whitespace and conflict-marker check on both unstaged and staged changes. |
| `aos check git` | Check Git object connectivity with `git fsck --connectivity-only`. |
| `aos check rust` | Run `cargo test --locked` with bounded compiler and test parallelism. Requires a lockfile. |
| `aos check python` | Run `python3 -B -m unittest discover`. Use `.venv/bin/python` if present. Start discovery in `tests/` when Python files or packages are detected there. |
| `aos check npm` | Run `npm --offline test` with `CI=true`. The project supplies its own test command. Install dependencies separately. |
| `aos check pytest` | Run pytest without bytecode writes or its cache plugin, using the local virtual environment when present. |
| `aos check node` | Run the built-in Node test runner with bounded concurrency. |
| `aos check typescript` | Type-check the root `tsconfig.json` with `tsc --noEmit`. |
| `aos check go` | Test all packages with the local toolchain and module proxy disabled. `-count=1` runs tests even on unchanged inputs. |
| `aos check cmake` | Configure and build in `build/`, then run CTest. Missing tests fail the check. |
| `aos check maven` | Run the Maven test phase offline with `failIfNoTests`. |
| `aos check dotnet` | Run `dotnet test --no-restore` for an existing solution or project. |
| `aos check ruby` | Run `rake test` from the project’s Rakefile. |
| `aos check php` | Use project PHPUnit or the packaged version with an existing configuration. |
| `aos check swift` | Run package tests with automatic dependency resolution disabled. |
| `aos check zig` | Run the build file’s `test` step and check for a fresh test count. Set `run.has_side_effects = true;` on the result of `b.addRunArtifact(tests)` to retain compiled objects and execute every time. For custom reporters use a CI `argv` step. |
| `aos check elixir` | Run Mix tests in the test environment with Hex offline and bounded schedulers. |
| `aos check make` | Run a literal `test` target in the root Makefile with a bounded job count. |
| `aos check perl` | Run TAP tests under `t/` with `prove`. |
| `aos check lua` | Execute `tests/run.lua` with Lua. |
| `aos check bash` | Execute `tests/run.sh` with Bash without loading startup files. |

A Python project can be a single test file. The console detects root-level `test*.py` for unittest and `test_*.py` or `*_test.py` for pytest. It checks for Python files and packages in the first 512 entries of `tests/` and for common root Python manifests. Filename discovery for Python and .NET shares one scan of up to 512 root entries. If discovery misses a file in a larger directory, run the underlying test command in that trusted checkout.

Only run tests in projects you trust. Tests and their lifecycle scripts run as the owner of the workspace. The npm offline option applies to npm's package access. Project code can still use the network. A passing command only establishes the result of that command. Check discovery and coverage for your project.

## Choose tests for a change

Run `aos test-plan` or call `verification_plan`. This read-only operation matches changed extensions to root runners, looks for likely tests by name and follows up to three levels of local imports. The `checks` list reports blockers such as a missing Cargo lockfile or npm test script. Review `analysis.partial`, `review_full_suite`, removed files and nested packages. Dynamic dependencies, build configuration and code outside the scan can require more tests.

When the Git observation is complete, unblocked checks include an argument list pinned to that observation. Inspect the project and run the relevant commands from the terminal. Check `aos capabilities` for current tool availability and resource holds.

Node must report a positive TAP pass count. Explicit empty unittest and Perl TAP results also fail. Go output consisting only of packages with no test files and standard Rust output reporting only empty suites fail when the complete log is available. Mixed suites can still pass. Custom harnesses and clipped output can hide missing tests. Inspect the expected test count even after success.

## Pin a test to an edit

Select **Require unchanged Git inputs** in the console or supply a Git fingerprint to a test command. A pinned test stops before launch if the fingerprint changed while it was queued or cannot be verified. After a successful test, the worker checks the inputs again. A detected change fails the job. A pinned job also fails if the final comparison is incomplete.

For example, to verify a Rust checkout and follow the result, run this from its root.

```sh
set -eu
hash=$(aos fingerprint | python3 -c 'import json,sys; print(json.load(sys.stdin)["sha256"] or "")')
test -n "$hash" || { echo "Review incomplete Git inputs first"; exit 1; }
id=$(aos check rust --expect "$hash" | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
aos wait "$id" 300
aos evidence
```

For a retry across an unreliable connection, generate a UUID before the first submission and pass it with `--id UUID`. A retry must use the same project, test kind and expected fingerprint. Reuse returns the existing job. Choose another ID for a deliberate new run.

- `aos jobs` shows up to 40 jobs for this project, with pending work first. The console lists jobs across the workstation.
- `aos job UUID` returns the state and available output. The worker keeps request IDs and the latest 200 logs. Each command captures up to 8 KiB from each output stream.
- `aos wait UUID [SECONDS]` prints the last observed job and exits successfully only for a pass. It waits up to 30 seconds by default. Choose 1 to 10,800 seconds. A timeout or disconnect leaves the job running.
- `aos cancel UUID` cancels a queued job or requests termination of a running job. Inspect the checkout for partial writes before continuing.

A standalone test has a one-hour limit. A CI manifest can set a total limit up to four hours. Other commands have two minutes each. If the worker crashes after claiming a task it records an interruption on recovery and leaves any later requests in order. A busy host can defer a heavy test while still accepting a map or diff check. [Resource limits and storage](operations.md)

**Duration** measures worker execution after the job is claimed, including any Git comparisons. It excludes queue and connection delays. The worker uses a monotonic clock and reports whole milliseconds in `elapsed_ms`. Older records and interrupted checks can lack this field. The console estimates their duration from the recorded timestamps when possible.

## Locate a failure

Run `aos diagnose UUID` for a job in this project, or `aos diagnose < ../build.log` for a log up to 96 KiB. The read-only `build_diagnostics` tool accepts either `job_id` or `log`. It groups repeated locations, filters paths against the current inventory, and returns present-day snippets and file hashes. It omits arbitrary log messages and outside paths.

For stored jobs, inspect `job.log_clipped` and `job.matches_requested_inputs`. A false value for the latter means the checkout has changed. A null value means no digest comparison was possible. Read the underlying log and confirm each location in the current files. After an edit, ask for a new plan and verify the new fingerprint.

## Hand off a result

Use **Compare current files** on a completed test, `aos evidence` in the terminal or the read-only `verification_status` MCP tool. The last two return the current Git fingerprint and the most recently submitted test for each runner in the project. They omit raw command output.

| `matches_current` | Interpretation |
| --- | --- |
| `true` | The test passed with matching Git inputs before and after the run. The same fingerprint is visible at this observation. |
| `false` | A comparable successful run exists and the Git inputs have since changed. |
| `null` | No valid comparison is available. Inspect job state, the working tree and the test output. |

The fingerprint includes the Git revision, index changes and bounded changed and untracked content. Ignored files, dependencies outside Git, toolchains, environment variables and changes reverted between observations are outside the comparison. A fingerprint is evidence for review. It grants no permission to skip CI or publish work.

The MCP protocol exposes only read operations. To start or cancel a check, use a terminal under the normal command approval policy or the authenticated console.
