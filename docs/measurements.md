# Agent OS validation notes

Measured on 14 and 15 December 2026 on a small VPS shared with existing applications. Each section names the build it covers. They do not predict model latency, hosted token throughput or performance on another machine.

## Execution and release checks in 0.9.0

The Mac passed 156 Rust and 44 Python tests. The Linux worker passed 164 Rust and 44 Python tests. Both passed formatting, syntax checks and strict Clippy. The [measurement report](benchmarks/0.9.0.md) covers 288 complete project runs over two storage configurations and three separate timing intervals for every named test.

The SDK tests compared aligned, unaligned and page-edge inputs from C, C++ and Python. Output checks covered matching, missing, changed and extra bytes, nonzero exits, timeouts and private diagnostics. The mixed fixture checks covered independent writes, reads, changes behind an existing descriptor, missing monitors and bounded copy slots. A separate low-quota run changed from waiting to computing while preserving timing history.

The release tests used signed bytes and rejected changed metadata, broken signatures, expired proposals, sequence downgrades and conflicting versions, inconsistent detached files and altered payloads. The Claude Code proposal matched the signed native manifest. A different signing fingerprint, a changed manifest and a same-length executable modification each failed validation. Offline sealing of the previous pins reproduced the existing tree records byte for byte.

## CI and agent checks in 0.8.0

The Linux build passed 136 Rust and 42 Python tests. The Mac passed 130 Rust and 42 Python tests. Both passed strict Clippy. The [project benchmark](benchmarks/0.8.0.md#full-project-on-two-vcpus) checked all 178 Linux test names and results in 128 uninstrumented runs. Separate [individual measurements](benchmarks/0.8.0.md#individual-tests-on-one-cpu) record time inside the tests, with process launches and during concurrent suite execution.

We tested read-only sharing on RAM and Btrfs, including denied or lost watches and clean closes of inherited handles. The optimized worker accepted 8,832 clean suites and rejected all 384 suites that changed permissions and data, replaced the file or added a sidecar. A separate [17-language check](benchmarks/0.8.0.md#checking-the-complete-export-in-17-languages) read every record of a new 64 MiB input, with a negative control that corrupted only the last row.

The [private Mac client check](../scripts/check-ci-client) exercised shared inputs through a real Linux worker and console. Browser checks covered compact layouts and both themes in Chromium, Firefox and WebKit. All [19 built-in runners](../scripts/check-runners) passed through the queue, a project pipeline and independent groups. The agent checks covered browser access, guarded edits and all 32 tools through a local Codex session. Seven language servers returned workspace references. Swift returned references in the open file and correctly reported partial coverage.

## CI and agent checks in 0.7.3

The Linux build passed 132 Rust and 42 Python tests. The Mac passed 128 Rust and 42 Python tests. Both passed strict Clippy. We verified the same 174 Linux names in 192 timed runs over three comparisons. [The report](benchmarks/0.7.3.md) separates the effect of storage from the effect of changing concurrent group limits.

A failure during the first storage control exposed stale ignore rules. After the fix, warm project queries matched Git through writes, truncations and delayed closes on ext4, Btrfs and tmpfs. The seven Linux workspace tests passed 500 times with six test threads. Tests checked both correct visibility after an ignore change and continued use of the index after a guarded file exchange.

## CI and agent checks in 0.7.2

The VPS passed 131 Rust and 42 Python tests. The Mac passed its 128 Rust and 42 Python tests. Both Rust targets passed strict Clippy. The [runner check](../scripts/check-runners) tested all 19 runners through the ordinary queue, the CI pipeline and independent groups. Every group used tmpfs. The negative checks caught empty Rust and Go suites, a skipped-only Node suite and a cached Zig result.

The [private client check](../scripts/check-ci-client) exercised the new and previous claim protocols, the first failure with a sibling still working, complete private log tails and cleanup. The [capacity check](../scripts/check-capacity) verified an actual job stayed queued with too few process slots, started after release with no new submission and reported the original input fingerprint. A signed-out local Codex app server discovered and invoked all 32 tools, and the [repair check](../scripts/check-agent-flow) verified a guarded change after a real test failure.

The [measurements](benchmarks/0.7.2.md) include full-suite execution, one-CPU results for every test, release comparisons and a separate control under Mac contention.

## CI and agent checks in 0.7.1

The Linux build passed 131 Rust and 42 Python tests on the VPS. The Mac passed 128 Rust and 42 Python tests using the repository's [GitHub Actions entry point](../action.yml). Both project pipelines passed lint and formatting checks. The [private client check](../scripts/check-ci-client) exercised real worker and console processes on Linux. It checked the first failing group, progress while another group was active, cancellation, stale inputs, maintenance and operating mode restrictions. The UI fixtures verified running and completed failures, including narrow windows, in Chromium, Firefox and WebKit.

The [execution report](benchmarks/0.7.1.md) compares whole suites, a competing Go package, individual tests, changing Git inputs and seven concurrency limits on a Mac. It separates time spent running tests from compiler time and reports the CPU trade-offs.

## CI and agent checks in 0.7.0

The Mac ran its own [CI manifest](../.aos/ci.json) using the GitHub Actions entry point and passed 126 Rust and 42 Python tests. The Linux build passed 129 Rust and 42 Python tests natively on the VPS. Both include formatting and lint checks in the project pipeline. The CI console fixtures covered live log updates, resource usage, progress, the slowest group, disconnection, responsive layouts and both themes in Chromium, WebKit and Firefox.

[All 19 native runners](../scripts/check-runners) passed three paths on Linux. Each completed an ordinary queued check, a queued fingerprinted pipeline initialized with `--scratch-mib 32` and an independent group. The groups used tmpfs. The Go test wrote a marker for each execution. Zig's build runner had to execute its tests on each invocation and reject a separate cached-only result. Rust, Go and Node rejected empty or fully skipped suites in the negative checks. These are compatibility checks. A successful runner probe supplies no speed guarantee for other projects.

The [execution report](benchmarks/0.7.0.md) compares time and CPU with identical named project checks across variants. It also covers overlap of waiting work, memory-backed files, copy-on-write and a separate upstream Go test failure. See the [reproduction guide](test-execution.md#reproduce-the-comparisons) for the workloads and their limits.

## CI and agent checks in 0.6.0

The Mac ran its own [four-step CI graph](../.aos/ci.json) using the GitHub Actions entry point. Formatting, strict Clippy, syntax checks, 100 Rust tests and 41 Python tests passed. Linux passed 103 Rust tests and 41 Python tests with a local copy of the locked dependencies. The release executables also ran these checks in disposable workspaces on the VPS.

- The [runner fixtures](../scripts/check-runners) exercised all 19 runners through both the queue and the CI graph. The Rust, Go and Node fixtures also had to reject an empty or fully skipped suite.
- The [Mac CLI test](../scripts/check-ci-client) followed a passing job, rejected an outdated revision before submission and propagated a failed job. The GitHub CLI reached a real device prompt in a temporary home. Cancelling it left no credentials or user session bus. The success path uses a fake provider in [automated tests](../src/system/github_tests.rs) so no human authorization is needed for the test suite.
- A signed-out [Codex app server](../scripts/check-codex) discovered and invoked all 32 MCP tools locally. The [repair workflow](../scripts/check-agent-flow) verified an actual failing test, a guarded two-file repair and a passing test tied to the new inputs.
- The [small-machine test](../scripts/check-capacity) used Linux quotas of 0.25, 0.5 and 1.5 CPUs with 128, 448 and 512 MiB respectively. Eight 50 ms waits ran in both schedulers. The CI peak with default estimates was one, one and two. With 100 millicores and 16 MiB per wait the peak was two, five and eight. The 1.5-CPU test also exercised a 250,001-entry index. Direct reads kept working after a full inventory was refused.
- The [language server checks](../scripts/check-inspect) verified definitions, hover text, references and stale input rejection in eight languages. Swift reported file-only results. The [isolated browser check](../scripts/check-browser) exercised a form and a private screenshot without opening a shared desktop.
- The console fixtures covered a live job, a failed dependency, CI-only mode, phone and desktop layouts, and light and dark themes in Chromium, WebKit and Firefox.

See the [workload measurements](performance.md) for timings and the difference between CPU utilization, time saved by reordering and work moved earlier. To repeat the private client test, run `python3 -B scripts/check-ci-client /path/to/bin/aos` on Linux with `aosd` and `aos-worker` beside the executable. The client test starts an isolated console and worker. The [coexistence test](../scripts/check-coexistence) uses a private worker unless you explicitly add `--installed`.

## Agent tools and workload limits in 0.5.0

The fast suites passed 80 Rust and 37 Python tests on the Mac and 83 Rust and 37 Python tests on Linux. They include conflicting edits and rollback, paged Git diffs, stale cursors, import cycles, diagnostic path filtering, and resource changes between launches. The [paired performance report](performance.md) measures local command and MCP latency separately.

The Linux checks ran as the workstation user in disposable directories on the VPS. Each resource test ran inside a separate systemd service with CPU, memory and task limits. Swap was disabled for that service. The table shows peak simultaneous steps for eight independent 50 ms waits. A step in the last column requested 100 millicores and 16 MiB. Default steps make a more conservative reservation.

| CPU quota | Memory ceiling | Task limit | Default peak | Peak with estimates |
| ---: | ---: | ---: | ---: | ---: |
| 0.25 CPU | 96 MiB | 24 | 1 | 2 |
| 0.25 CPU | 512 MiB | 100 | 1 | 2 |
| 1 CPU | 64 MiB | 16 | 1 | 2 |
| 1.5 CPUs | 768 MiB | 64 | 1 | 8 |
| 2 CPUs | 96 MiB | 24 | 1 | 4 |
| 2 CPUs | 512 MiB | 10 | 1 | 1 |
| 2 CPUs | 768 MiB | 64 | 2 | 8 |

These are limits on individual jobs inside a running machine. The native installation still requires at least 3 GiB of RAM. Each [capacity run](../scripts/check-capacity) checked the observed caps, forecast, completion and input order. An impossibly large final reservation had to stop the entire plan before the first command wrote a marker. A separate simulation put two six-thread builds under a ten-task ceiling, then reduced free memory while one build ran. The planner admitted one smaller step and rejected the second until the next sample.

### Verify a repair and recover from limits

- [Failure and recovery](../scripts/check-agent-flow) used a real worker and a private queue. An import led to a failing Python assertion. The same project could retrieve the location and a different project could not. The test previewed and applied a two-file fix, confirmed that the earlier diagnosis was stale, rejected a job pinned to old inputs and matched the final successful test to the working tree.
- [Runner checks](../scripts/check-runners) exercised all 15 language runners. Deliberately empty Node, Rust and Go projects also had to fail. The repair flow and the Python, pytest, Ruby and PHP fixtures ran under a separate 0.5 CPU, 448 MiB and 48-task limit.
- [Codex integration](../scripts/check-codex) started a temporary signed-out app server, discovered all 31 tools and called each one. Claude Code also connected to the same build through stdio in an empty home. Neither test sent a hosted model request.
- [Language server checks](../scripts/check-inspect) verified a definition, hover text, two locations and rejection of an old hash in eight languages. Swift reported current-file highlights as partial. Rust, Go, Python, C, C++, JavaScript and TypeScript reported workspace references. An [isolated Firefox check](../scripts/check-browser) submitted a local form, checked the DOM and verified the size and permissions of the resulting image. Neither check requires a shared desktop.
- [Oversized inventory](../scripts/check-capacity) ran with `--large`. A 250,001-entry index exceeded the full map cap. A paged read of a known file worked, including in the same batch as the rejected map. A private file stayed excluded.

To repeat on an installed workstation, run the following as the workspace user in the source checkout. The capacity flags check limits already imposed by Linux. They do not set limits. The compiler fixtures use a separate home and can take several minutes.

```sh
aos_bin=$(command -v aos)
python3 -B scripts/check-agent-flow "$aos_bin"
python3 -B scripts/check-codex "$aos_bin"
python3 -B scripts/check-inspect "$aos_bin"
python3 -B scripts/check-browser "$aos_bin"
python3 -IB scripts/check-capacity "$aos_bin" --large
python3 -B scripts/check-runners "$aos_bin"
```

## Package reporting in 0.4.3

The Mac console's update action retrieved 0.4.2 from the stable channel. The worker switched after idle with the T3 process and boot ID unchanged. The previous updater left the development inventory tagged with the old release. All 15 runners remained available but the console lost its package list until a channel check repopulated it.

The 0.4.3 manager re-reads installed versions after a verified worker or console switch. Recovery rehearsals on the VPS used isolated release state and the actual package database. Both paths reported all 106 versions and discarded the old pending plan. Tests also cover a failed package query, a retry, an interrupted finalization and a missing requirement on an otherwise unchanged runtime. The Rust tool implementations are unchanged from 0.4.2.

## Agent tools in 0.4.2

The [performance report](performance.md) compares navigation on a real source tree and two generated projects. It also compares 30 paired read, edit and lookup cycles with the installed 0.4.1 binary. After each cycle the harness read back the expected file digest and lines.

The fast suite passed 50 Rust and 34 Python tests on the Mac. The VPS ran three more Linux watcher tests for 87 total. Two tests exercise the difference between a complete same-path exchange and two ordinary moves that remove a file. A separate live check changed ignore rules, moved files, rewrote contents and deleted paths on 10,000 and 100,000 files.

## Agent tools in 0.4.1

Including process startup, 20 sequential filename lookups took 26.28 ms versus 94.37 ms for separate Git processes on 10,000 files. They took 153.90 ms versus 436.34 ms on 100,000 files. A Python dictionary built once from Git completed both static sequences faster, including its setup. A separate alternating comparison against 0.4.0 used the same 10,000 files for 30 trials. Median time to start a fresh command and get a project map fell from 18.51 to 15.13 ms. Filename search fell from 19.87 to 16.15 ms and an excerpt from 25.08 to 21.40 ms. A four-symbol trace changed little, from 71.68 to 70.83 ms.

The fast suite passed 49 Rust and 34 Python tests on both hosts, plus a Linux-only watcher test on the VPS. A temporary Codex app server invoked all 18 MCP tools without a hosted model turn. All eight inspection fixtures returned a definition and two occurrences. On a cold Swift project these were current-file highlights, labeled partial. The seven other fixtures returned workspace references.

## Agent tools in 0.4.0

The 0.4 candidate and installed 0.3 binary ran in turn on the same two-vCPU VPS. Each process built a fresh inventory, followed by 40 warm calls per query over MCP. The fixture used 100,000 Git index entries. It measures path queries without opening 100,000 source files. Values are milliseconds.

| Operation | 0.3 | 0.4 |
| --- | ---: | ---: |
| First map, single run | 124.981 | 140.533 |
| Warm map, median / p95 | 0.072 / 0.105 | 0.109 / 0.212 |
| Exact file, median / p95 | 0.645 / 0.783 | 0.443 / 0.592 |
| Broad file search, median / p95 | 4.574 / 5.179 | 2.928 / 3.381 |

Broad searches can reuse a matching prefix across adjacent names. A separate 16-round alternating run compared ranked results for 13 queries. The median for `module` fell from 5.710 to 4.183 ms. The `.rs` suffix was effectively unchanged at 4.669 and 4.685 ms. First maps and some warm results took longer in the paired run. Host load, page cache, filesystem state and names all matter.

With 10,000 files on disk, the 0.4 first map took 15.342 ms and warm maps took 0.089 ms at p50. Four independent symbol scans took 210.104 ms. One grouped trace took 46.362 ms on the same build. These calls include JSON and local transport, excluding a hosted agent turn.

The 0.4.0 suite ran 47 Rust and 32 Python tests on both hosts, plus a Linux-only watcher test on the VPS. Separate commissioning checks exercised all 18 MCP tools through a temporary Codex app server, all 15 language runners on offline fixture projects, and language server inspection in eight languages. SourceKit returned hover and a definition but no references on a cold Swift fixture. Inspect partial results before editing. The full compiler tests are deliberately separate from the fast loop. A cold Zig build in a disposable home took about 142 seconds.

```sh
python3 scripts/check-codex /usr/local/bin/aos
python3 scripts/check-runners /usr/local/bin/aos
python3 scripts/check-inspect /usr/local/bin/aos
python3 scripts/check-browser /usr/local/bin/aos
```

### Upgrade checks

A trial upgrade from 0.3.0 exposed a profile with mixed Btrfs copy-on-write settings. The old manager could not clone all files and kept the previous services available. Sequence 122 was never published. The 0.4.0 release at sequence 123 kept the provider manifest stable. Its checkpoint helper verified save, restore and discard with mixed files and enough free space for a full copy. The native installation reported 106 development packages. The daily package path staged and applied a real tmux update from `3.4-1ubuntu0.2` to `3.4-1ubuntu0.3` at idle.

The host's scheduled update timer fetched the signed 0.4.1 release, sequence 124, from GitHub without a manual check. It staged in 24 seconds, deferred when T3 activity returned, then restarted its idle interval. Activation took 28 seconds after the final gate. The boot ID stayed the same and sequence 123 remained available for rollback. The live console found and ran a standalone Python test without project metadata. The reported input digest matched the checkout.

## Project tools in 0.1

The candidates used the native x86-64 Rust release binaries, a 2-vCPU VPS with about 3.7 GiB of RAM, a 38 GiB host disk and a compressed 12 GiB Btrfs workspace. The test invoked the installed Git executable and one long-lived `aos mcp` process per fixture, accounting for the stdio and JSON round trip. Each warm measurement used 40 requests. The p95 is the nearest-rank 38th sorted sample. Time is in milliseconds.

| Fixture | First map | Warm map p50 / p95 | Exact filename p50 / p95 | Broad path query p50 / p95 |
| --- | ---: | ---: | ---: | ---: |
| `7b00d72` with 100,000 synthetic Git index paths | 125.280 | 0.127 / 0.230 | 0.592 / 0.794 | 5.245 / 6.351 |
| `7b00d72` with 100,000 files on disk | 159.768 | 0.126 / 0.208 | 0.667 / 1.265 | 3.285 / 5.667 |
| `d627eed` with 100,000 files and Linux watches during a rebuild | 190.052 | 0.160 / 0.236 | 0.386 / 0.448 | 5.683 / 7.871 |
| `9252b13` with 100,000 files and a unique final declaration | 221.733 | 0.087 / 0.201 | 0.561 / 0.669 | 3.340 / 6.049 |

The first disk-backed run returned the first 25 text matches in 0.500 ms at p50 and 1.123 ms at p95. The watch-enabled build took 0.942 ms at p50 and 1.268 ms at p95 for the same query. Because the second run overlapped a Cargo rebuild, these runs cannot isolate the cost of the watcher. Every file contains the same short matching line. This measures early results. Rare or absent text may require many more reads. The search stops at a time or byte budget and reports incomplete results. The first map includes inventory creation in a fresh process. The host page cache was left intact and no unrelated VM work was stopped.

The `9252b13` run measured the first 25 text matches at 0.706 ms p50 and 1.203 ms p95. A separate query looked for one whole identifier in the very last file. With the 1,000-file package specified, this took 13.318 ms p50 and 23.348 ms p95. An unrestricted scan reached it in 1,067.584 ms across four requests, counting all 100,000 files and zero skips. This single full scan illustrates the cost of checking every file. An empty page with a `next` token still has work left.

Reproduce with a normal workspace user, Git, Python and enough space for disposable files. Fixture creation and cleanup are outside the timed queries.

```sh
TMPDIR="$HOME/.cache" python3 scripts/benchmark --binary /usr/local/bin/aos --paths 100000
TMPDIR="$HOME/.cache" python3 scripts/benchmark --binary /usr/local/bin/aos --paths 100000 --materialize
python3 scripts/check-codex /usr/local/bin/aos
```

An independent run against the Codex app server discovered eleven tools, mapped a one-file temporary repository, found a specific declaration and continued a scoped reference search to the next line. The test runs with an isolated home, ephemeral read-only thread and no hosted turn. Both the handshake and tool-list tests cover the [MCP 2026-07-28 discovery schema](https://modelcontextprotocol.io/specification/2026-07-28/schema) and older initialization requests. Claude Code was registered separately. Its project trust prompt remains the operator's decision.

## Source search in 0.2

The same VPS ran two comparisons with opposite run order. Each pair used a new Git fixture with 100,000 small on-disk files. Every file contained one short Rust declaration. Only the last file defined four additional identifiers. The old binary was release 0.1.1. The 0.2 candidate introduced a bounded multi-symbol query, a reusable read buffer, a single [Linux path resolution call](https://man7.org/linux/man-pages/man2/openat2.2.html) on supported kernels, and selective invalidation of the path inventory on edits.

| Measurement in milliseconds | 0.1.1 first | 0.2 second | 0.2 first | 0.1.1 second |
| --- | ---: | ---: | ---: | ---: |
| First map | 262.803 | 223.709 | 248.098 | 121.244 |
| Warm map p95 | 0.190 | 0.238 | 0.171 | 0.122 |
| Exact filename p95 | 0.896 | 0.748 | 0.853 | 0.801 |
| Map after in-place edit p50 | 237.855 | 0.119 | 0.104 | 224.753 |
| Scoped last reference p95 | 22.388 | 7.820 | 10.106 | 11.268 |
| One full reference scan | 1,578.962 | 499.737 | 600.536 | 1,029.307 |
| Four separate full scans | 4,979.909 | 1,760.826 | 1,946.641 | 5,638.514 |
| Four names together in one pass | unavailable | 421.690 | 428.808 | unavailable |

Each full scan followed every continuation and checked all 100,000 files with zero skips. The first map includes Git inventory creation. The two versions had similar warm map latency and variable cold times. The edit test measured seven in-place writes, checking the following excerpt against the new bytes each time. Editors that save by renaming a file trigger a fresh inventory. The samples share a VM and its page cache. They measure path operations on many small files. The cost of parsing large files or delivering many matches can differ substantially.

To compare builds, pass `--baseline /absolute/path/to/older/aos` to the materialized benchmark. Both binaries must support scoped reference queries and checked excerpts. The new binary must also support `trace_symbols`. The process does not drop caches or need privileges.

A local Codex app server discovered 13 tools. It queried two symbols together, used the resulting SHA-256 to read a file, and detected a same-length edit with `git_fingerprint`. The native verification worker correctly failed a successful Cargo command when its test changed an input. An unchanged rerun passed with the expected hash. Adding an untracked private file produced a successful test with an explicit incomplete comparison and no digest.

## Search and mapping in 0.3

The VPS repeated the same on-disk fixture with the released 0.1.1 and 0.2 binaries and two signed 0.3 builds. Run A tested oldest first, ending with `d66b58a`. Run B tested newest first, starting with `aaf2211`. Each run used a fresh set of 100,000 small files. All full scans visited every file with zero skips. Each column includes a fresh tool process, 40 warm samples per common query, seven in-place edits and a single measurement per full scan.

| Time in milliseconds | A · 0.1.1 | A · 0.2 | A · 0.3 | B · 0.3 | B · 0.2 | B · 0.1.1 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First map | 226.318 | 155.093 | 220.752 | 174.711 | 117.871 | 139.943 |
| Warm map p95 | 0.240 | 0.136 | 0.216 | 0.144 | 0.132 | 0.149 |
| Exact filename p95 | 0.963 | 0.429 | 0.781 | 0.576 | 0.557 | 0.748 |
| Map after in-place edit p50 | 186.486 | 0.178 | 0.104 | 0.082 | 0.081 | 224.315 |
| Scoped last reference p95 | 19.384 | 7.802 | 9.543 | 7.381 | 8.401 | 16.163 |
| One full reference scan | 1,801.786 | 414.756 | 675.851 | 535.735 | 465.096 | 1,039.959 |
| Four separate full scans | 4,753.202 | 1,763.070 | 2,522.951 | 1,893.521 | 1,805.920 | 4,183.183 |
| Four names together in one pass | unavailable | 519.933 | 439.769 | 474.757 | 451.381 | unavailable |

In run B, asking for four symbols together took about a quarter of the time required for four individual scans in 0.3. The first map still took about 175 ms. The two 0.3 builds took longer to produce the first map than 0.2 in both runs. The combined scan timings varied in both directions. Treat these runs as workload checks on a shared machine.

## Verification in 0.3

A real startup test caught a race between creation of the worker socket and creation of all queue tables. The corrected worker installs the schema and upgrades in one transaction, recovers interrupted work and only then binds its socket. On the VPS, all 16 starts with new databases accepted the first submitted map. The median for creating the worker, creating a small repository, submitting and observing a completed job and stopping the worker was 84.3 ms.

The signed candidate ran synthetic npm and Python checks on the workspace volume. Worker time was 571 ms for npm and 103 ms for Python. Including the deliberate duplicate submission, CLI processes and polling for completion, the same requests took 803 ms and 214 ms. The npm script wrote one marker. After another edit, both prior results reported a mismatch and the worker refused to launch a test pinned to the old fingerprint. An empty Python suite failed.

After activation, the live queue passed the same checks. The database integrity and foreign key checks passed after upgrading 129 existing job records. A browser queued pinned Python and npm tests, compared the inputs and paged through 85 references. A second client edited the file. The browser rejected the obsolete excerpt, displayed the new content after a fresh query and marked the prior result stale. At a 360 × 780 viewport, keyboard navigation opened the last of 40 jobs and restored focus to that row on return.

On macOS, one warm run of `./scripts/test` took 0.87 seconds for 35 Rust and 18 Python tests, including a real worker process and retrieval of its result after shutdown. The Linux suite also exercises file watches. On both machines, `scripts/check-codex` started a signed-out Codex app server, discovered all 14 local tools and called each one. The test did not submit a provider turn.

## Queue and desktop

A real queue test exposed a delay of several seconds when a worker socket had just been registered. The original fix waited for writability before sending the hint. With the fix on the VPS, eight map submissions against the Agent OS checkout took 13.85–18.26 ms from local HTTP submission through observing completion. Three warm Rust test jobs took 779–865 ms. The queue includes process startup, Git and SQLite writes. It is separate from cached in-process tool time.

In 0.3 both HTTP and CLI clients send a nonblocking datagram after committing the request. The worker also polls for durable jobs every eight seconds in case delivery fails. Log cleanup uses the partial index of retained logs. On the VPS, an in-memory SQLite 3.45.1 fixture with 100,000 jobs and 201 retained logs returned the same single log to discard in 9.69 ms with a table scan and 0.059 ms with the index. These are medians of 25 selections each on the system SQLite. This isolates the selection query and excludes updates, disk writes and the worker's bundled SQLite.

A later native run of the expanded suite required about 26.5 seconds to rebuild changed dependencies and 748 ms for the next warm check. A full initial build took roughly 136 seconds with a single compiler slot. Keep cold build time separate from test execution.

With the desktop stopped, the agent service group used about 222 MiB of anonymous memory in one post-boot sample, plus reclaimable file cache and kernel memory. A desktop session ran Xfce, a terminal and Firefox. Disconnecting and reconnecting preserved the terminal. The test confirmed the workspace could run Git, Cargo and `aos`. The host reported no cgroup OOM kills during these checks.

## Deployment and failure cases

- Invalid signatures, replayed sequences, changed release contents, unsafe archives, interrupted writes, stale file hashes and duplicate or cancelled jobs have fast offline regression tests.
- A deliberately unhealthy test release in staging restored the previous console and left its worker and T3 processes running. A pending job prevented disruptive work. New job and pairing requests were rejected during a native drain.
- A signed reboot-required candidate went through the normal maintenance timer on the actual VPS. Its boot ID changed and `agent-os.target` reached active state 9.928 seconds into userspace. Systemd measured 14.999 seconds for total startup. These figures exclude the provider's virtual hardware reset and SSH reconnect.
- After boot, the workspace, pseudoterminals, cgroups, private networking, Mac launcher, T3 and queue were available. All four prior containers retained their identities, the database health check passed and nginx and SSH were active. The desktop remained off. A subsequent worker update kept the T3 process running.
- Cutting the SSH connection during a desktop session left its process running. The browser retained its last readings and timestamp through repeated navigation and restored live monitoring and desktop access after reconnection.
- A read-only checkpoint on the native Btrfs volume recovered an uncommitted test file byte for byte after its live copy was removed. The test rejected duplicate names, links and parent traversal and verified that the workspace user could not read the snapshot directly.
- A simulated interruption after closing the real T3 gateway socket and desktop path left the pending reboot marker in place. The next maintenance pass restored both entry points. T3 and the worker kept their process IDs. This test stopped before issuing a reboot.

## Limits

Queries use a bounded, short-lived path inventory. The CLI starts a new process per invocation. MCP and web clients reuse the index. On Linux, structural events invalidate it between calls. At most 1,024 subdirectories are watched. The inventory is refreshed after 30 seconds, or three seconds when monitoring is unavailable. Files added to a previously empty, unwatched directory may need an explicit refresh. Use `refresh: true` after structural changes. Content reads reopen files without following symlinks. Declaration and candidate-test matching are heuristics. Neither speed measurements nor successful recovery checks establish universal performance or security guarantees.
