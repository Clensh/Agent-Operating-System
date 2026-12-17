# Run CI on Agent OS

Use the same `.aos/ci.json` in a terminal, on the private workstation and in GitHub Actions. A terminal run prints its result on completion. A queued job survives a disconnect and records the Git inputs it verified. **Run only trusted projects on the workstation.** A manifest can execute arbitrary programs with workspace access.

Already have a test command? Use [`aos ci exec -- npm test`](ci-exec.md) in the existing job to preserve its arguments, output, coverage and exit status. For a reusable graph, start with the manifest below.

## First run

From a trusted Git checkout on the workstation, create a starter pipeline once. Omit the first command if the project already has a manifest.

```sh
aos ci init
aos ci plan
aos ci run --summary
```

`init` detects common root markers and refuses to replace an existing file. Review the result and commit it. For explicit choices use `aos ci init rust pytest` or any names from the [runner catalog](checks.md). Run `aos capabilities` to see which tools are installed. Any other available compiler or test program can be an `argv` step.

When **all temporary data is disposable**, `aos ci init --scratch-mib 64` adds a private 64 MiB request per detected runner. You can also specify names, for example `aos ci init --scratch-mib 32 python node`. The value accepts 1–2,048 MiB. The generated total adds that amount to a 128 MiB working estimate per runner. Review both values for your compilers and tests. Leave this option out for storage or crash-recovery checks. See [disposable test data](#disposable-test-data) for fallback behavior.

In a Git checkout directly under `~/Projects`, run `aos check ci` to queue a complete, fingerprinted run. Follow it with `aos wait UUID 120` or open **Jobs**. The console shows live step and group progress, timings, artifact reuse, sampled resource use and a private tail of recent command output. When a group fails, the console and Mac client show its name as soon as the worker reports the first failure. Successful multi-group suites show the slowest group. Logs can contain sensitive data. Keep secrets out of command output. Final output prioritizes failures. **Projects → CI pipeline** previews the schedule before submission. The `ci_plan` MCP tool gives Codex and Claude the same read-only preview.

On Linux, the worker signals a change on its existing lock file after recording a job transition. `aos wait` and the live console use [inotify](https://man7.org/linux/man-pages/man7/inotify.7.html) to wake up and read the committed state from SQLite. The console shares one watch across viewers, coalesces bursts to at most ten queue refreshes per second and preserves the one-second clock for resource samples. Both paths still recheck on a timer if a notification is lost or the worker predates this feature. Leaving a wait or closing the connection never resubmits a job.

A queued check can wait for memory, process slots, disk space or lower storage pressure. The Mac client prints a new hold reason when it changes. Check `aos jobs` and the `restriction` field in `aos resources` before resubmitting. If the queue is waiting for capacity and no jobs are running, the worker checks all limits after 125 ms and backs off to once per second. Between checks, it can read just the limiting memory and process counters every 16–160 ms. A drop of at least 4 MiB or one task prompts a full check. These extra reads stop after 33 holds. An empty queue needs no counter polling. It keeps the original job and input fingerprint. The [capacity test](benchmarks/0.7.2.md#worker-and-console-changes-in-072) measures recovery after a temporary limit clears.

### Choose Node for one project

For a project with an `npm test` script, `aos ci init --toolchain node24 npm` creates a starter manifest with the runtime pinned. Omit the final `npm` to detect runners. Only the `npm` and `node` runners receive this pin. Creating the manifest reads project markers without starting Node. Planning and running it require the selected SDK.

Agent OS installs the primary Node LTS line and Node 24 side by side. Keep the primary version for the host and use the version the project tests in CI. For a trusted project that needs Node 24, run the following from the checkout.

```sh
aos with node24 -- node --version
aos with node24 -- npm ci
aos with node24 -- npm test
```

Set `"toolchain": "node24"` on each relevant test step. The selection applies to `argv`, built-in runners and the entire suite, including discovery, fixture generation and child commands. For example, `{"id":"frontend","toolchain":"node24","argv":["npm","test"],"memory_mib":1024,"report":"vitest"}` uses Node 24 and requires a complete Vitest summary.

The selector adds the versioned directory containing `node`, `npm` and `npx` to the front of that command’s `PATH`. Absolute paths and programs that replace `PATH` can choose another runtime. A missing or mismatched installation stops planning. Other steps keep their own settings. The selector does not install dependencies, inspect project files to choose a version or switch the host runtime. Use the same selection when installing dependencies and running tests, especially for native modules. A `prepare` step uses its own build identity and does not accept a step-level selector.

### Check a project's browsers before a long run

From a trusted checkout with dependencies installed, check the exact engines the project needs. For a Node 24 project using Playwright, install the browser revisions selected by the local CLI, then test them under that same toolchain.

```sh
aos with node24 -- node node_modules/playwright/cli.js install chromium webkit
aos with node24 -- aos ci browsers chromium webkit
```

Omit `aos with node24 --` for the default Node runtime. The first command downloads browser builds. Run it as the workspace user. The native Ubuntu development profile supplies the shared libraries, fonts and virtual display tools for Chromium, Firefox and WebKit. It maintains them during idle package updates. Project browser builds remain under the project's control. Keep `PLAYWRIGHT_BROWSERS_PATH` consistent during install, check and test if you set it.

`aos ci browsers` accepts one to four distinct names from `chromium`, `chromium-full`, `firefox` and `webkit`. Use `chromium` for the default headless launcher. Add `chromium-full` if the project uses `chromium.executablePath()`. A shell-only install can pass the first check and fail the second. It loads the first resolvable local driver in this order, `playwright`, `@playwright/test`, then `playwright-core`. A broken driver stops resolution. The check starts one headless browser at a time, verifies layout on an offline page and closes it. JSON includes the Node version, driver, browser versions, timings and failures. Missing drivers, missing builds and failed launches exit nonzero. The probe never invokes an installer. The loaded dependency can execute code with your account's permissions. It runs only when requested, never during `plan`.

For example, make a step with `"id":"engines"` and `"argv":["aos","ci","browsers","chromium","webkit"]`. Reserve enough memory for a headless browser and use `"after":["engines"]` on the dependent suite. Match the toolchain on both steps. A successful check doesn't test an application's URLs, custom launch flags, credentials or fixtures.

### From the Mac

Use the private [SSH profile](operations.md). The following commands are independent.

| Command | Result |
| --- | --- |
| `agent-os github login` | Authorize GitHub CLI and Git HTTPS on the VPS with a device code. |
| `agent-os github clone OWNER/REPO` | Import the tip of the default branch into a new `~/Projects/REPO` on the VPS. An optional final argument names the directory. |
| `agent-os ci` | Check the same-named VPS checkout only if both working trees are clean and at the same commit. |
| `agent-os ci PROJECT` | Run against the **current VPS files**, including verifiable local edits there. |
| `agent-os ci PROJECT --commit FULL_ID` | Require that exact clean VPS revision. |
| `agent-os ci PROJECT --detach` | Return the job ID on acceptance. |
| `agent-os ci --resume JOB_ID` | Follow a queued or running job, or read its final result from the VPS. |

Clone is shallow, skips tags and submodules, and refuses an occupied name. It publishes only a successful checkout and stops if the workspace approaches its space reserve. Fetch additional history, LFS files or submodules explicitly as needed. The CI command never uploads local files, pulls a branch or resets a working tree. A mismatch stops the submission. The Mac prints each finished step with its duration, including checks that complete between live updates. Disconnecting leaves accepted jobs in the queue. A zero exit on a followed job requires a passing result and a matching verified fingerprint. With `--detach`, success only confirms acceptance.

When the SSH client reports that it could not open a TCP connection, the Mac can retry before requesting any operation. The ten scheduled delays total 75 seconds. Attempts stop sooner if connection attempts use up the 80-second retry window. Authentication failures, host key errors and ambiguous SSH diagnostics stop the connection. A lost GitHub reply does not cause a second request.

If SSH drops during submission or while you follow a job, the Mac can reconnect up to three times. It opens a fresh private connection and reads the original job ID. It checks the project and input fingerprint before reporting a result. A dropped reply might also mean the server never received the request. If the job cannot be confirmed, check **Jobs** before submitting again.

Use `--resume` on its own with the printed UUID. It works outside a Git checkout. If the project has changed since the job ran, the result covers the old input fingerprint. No test runs again. A job that has expired from the server's history cannot be recovered this way.

### Check a checkout before submitting

The Mac uses one private read to check capacity, the manifest and the Git fingerprint. On earlier hosts it falls back to the full plan and a separate fingerprint. It retries only the read when the host reports temporary pressure or returns HTTP 429 or 503. Five retries add at most 2.85 seconds of deliberate delay. The client sends each queue submission at most once.

Agents can request the same check in a checkout.

```sh
printf '%s\n' '{"preflight":true}' | aos call ci_plan
```

A `ready` reply includes `source`, `manifest_sha256` and `target`. Look for `queue` on a worker-backed request or `terminal` for local execution. `busy` means the step fits the host ceiling but lacks capacity right now. `exceeds_limits` means a step requires more than the configured ceiling. Other refusals identify an invalid, excluded or changing manifest, unavailable Git data or unverifiable inputs. Preflight starts no commands from the manifest, reserves no capacity and cannot predict a test outcome. The worker checks inputs and capacity again. Use `aos ci plan` for detailed dependencies, timing estimates and reservations.

## Define the work

This example uses built-in runners and a separate tool. Each argument is one array item. Shell operators have no special meaning unless an explicit shell interprets them.

```json
{
  "version": 1,
  "steps": [
    {"id": "format", "argv": ["cargo", "fmt", "--check"], "estimate_ms": 200},
    {"id": "engine", "runner": "rust", "inputs": ["src", "tests", "Cargo.toml", "Cargo.lock"]},
    {"id": "web", "runner": "node", "cwd": "web", "inputs": ["web"]},
    {"id": "report", "argv": ["./scripts/report"], "after": ["engine", "web"]}
  ]
}
```

- Give each step a unique ID and one of `runner`, `argv` or `suite`. `after` names earlier IDs. A failure skips its dependent branch while independent steps continue. Use a shared `exclusive` label for commands that write to the same build tree. It serializes those steps within this run. Different projects can run together in the durable queue, which admits a complete pipeline on its own.
- The manifest limit is 256 KiB with up to 128 steps and 64 concurrent commands. Top-level `parallelism` can lower that limit. A graph has one hour by default. Both the graph and individual steps accept `timeout_ms` up to 14,400,000 (four hours). A step always shares the remaining graph deadline. Extending the graph leaves the test framework’s own timeouts intact. Keep input paths relative to the project root and `cwd` inside it.
- Use `threads: "auto"` for a scalable command. Most native build runners do this by default. Interpreter checks start with one thread. The scheduler sets `AOS_THREADS` and common tool variables while respecting smaller configured limits. For a fixed request use a positive integer `threads`. For a mostly waiting single-threaded task use `cpu_millicores` from 1 to 1000. `memory_mib` is an estimate. These declarations guide scheduling. The kernel enforces the service limits.
- Inspect `budget`, `waves`, `thread_plan`, `memory_plan_mib` and `priority` in `aos ci plan`. Waves assume equal duration. The real scheduler launches work as soon as dependencies and capacity permit. It checks memory, process headroom and CPU quotas, and reduces concurrency under storage or memory pressure. With no fixed CPU claims, another task can use a fractional core above one full core.

For a program that already distributes tests across multiple worker processes, [size its pool at launch](test-execution.md#size-a-runners-own-worker-pool) using a numeric command argument or an environment variable the program reads. For a single test command you can require a [Vitest](test-execution.md#verify-vitest-results) or [pytest](test-execution.md#verify-pytest-results) count, or check a [JUnit XML inventory](junit.md) including identities and skip status.

For numerical work, check the [thread hints for libraries](test-execution.md#running-numerical-tests). A suite starts each test program with one thread. Use a separate step for a program that needs to exercise parallel kernels.

For a step that spends time scanning byte buffers, [`native_bytes`](native-bytes.md) exposes the Linux SDK to any runner and can accelerate selected JavaScript and TypeScript reductions and [byte searches](native-bytes.md#find-the-first-or-last-matching-byte) in direct Node tests. It defaults to false. Only use it with private, initialized data and no instrumentation. For several checks on each input, [compile a batch](native-bytes.md#several-checks-on-one-buffer) or use `aos ci reduce sum,count=0,first-out=32..126 COUNT MAX_MIB` from any runner. Native clients can also [combine numbers, ranges and byte sets](native-bytes.md#mix-numeric-range-and-set-checks) in one call.

### Run a ready check during a wait

On Linux, ordinary single-threaded CI commands with no explicit CPU claim can run while other independent commands are waiting. This works across languages. It leaves the commands, test inputs, assertion order within each process and dependency rules intact. It does change the order in which independent processes can start. Protect shared writable resources with `exclusive` or `after`.

- When ordinary CPU slots are full, a ready command can use measured idle time. The scheduler samples CPU after about 32 ms, or about 16 ms when a running command waited in a previous successful run. A quota change invalidates the sample. Memory, task limits, graph parallelism, deadlines, dependencies and locks still apply. Throttling and heavy CPU, memory or storage pressure suppress new overlaps.
- Without history, one extra command can start. A further short check can run when it is expected to take at least 64 ms and at most half the shortest active estimate. A successful extra command that ran for at least 64 ms on at most 10% of one CPU allows more overlap in this phase. This evidence expires when the phase drains.
- With matching history, a full idle core can start up to two predicted waits. A shared fractional slot can start only one command. Until a current run confirms waiting, the scheduler caps the number of predicted waits in flight at twice the CPU width, rounded up to whole lanes. It still measures available CPU before dispatch. If another predicted wait would take the last slot needed by ready CPU work, the scheduler can use the slot for that work. When every command was quiet, it normally tries one extra command before widening the group.
- Below one CPU, `subcore_gap_us` estimates the longest pause a continuously running thread could face after spending its quota. The scheduler takes the largest period minus quota across the worker and its visible ancestors. When that gap exceeds both 32 ms and a tenth of a predicted wait, a busy companion could delay the wake-up. While a predicted wait is running and a sensitive wait is ready or active, only other predicted waits can overlap. The scheduler tries the sensitive waits first. A missing gap or duration calls for the same caution. Agent OS leaves CPU caps and periods unchanged.
- Use `threads: 1` to keep a command on ordinary CPU admission. For strict serialization use `parallelism: 1`. Builds with automatic thread counts, fixture preparation, suites and commands with explicit CPU claims do not participate. Adaptive suites have their [own scheduling rules](#independent-test-groups).
- The live console and the Mac show the sampled CPU percentage when this happens. In JSON, `overlap_cpu_percent` records the sample, including zero, and `start_offset_us` records when the step began relative to the run. The sample describes the whole cgroup before dispatch. It does not measure the cost of the new command.

In a completed step, `observed_wait` marks a low-CPU command that voluntarily yielded and remained idle after accounting for CPU stalls. `previous_wait` reports a prediction from earlier verified timing data. Both fields are optional. A matching manifest and checkout path can contain changed code. Use `aos ci run --fresh` to ignore timing history while retaining live scheduling.

Jobs with long waits can finish sooner. Many processes waking at once can increase CPU time and individual test latency. See the [paired jobs and synchronized wake-ups](benchmarks/0.9.12.md) before tuning a workload with coordinated bursts.

### Wait for temporary capacity

A **queued** pipeline can wait for its own reservations even on a worker too small for a general build. Each command reserves its declared `memory_mib` or 128 MiB if omitted. A temporary shortage can defer the pipeline for up to 30 seconds from submission. After that the execution scheduler checks live capacity again. General worker holds such as low disk space, host pressure or too few process slots still apply. See [worker limits](operations.md).

If resources can change between admission and the first launch, set `"capacity_wait_ms": 3000` at the top level. This allows up to three seconds for memory or process slots **before any step starts**. It applies to terminal, queued and preparation runs. The default is zero for an immediate decision at launch. The maximum is 30,000 ms and the graph deadline still applies. Plan previews always check current capacity immediately.

On a shortfall the scheduler first checks whether the graph could fit under the known host and service limits. It rejects impossible reservations immediately. While waiting it checks the host role and maintenance state. Once there is room it rechecks the manifest, prepared inputs and any required Git fingerprint, then samples capacity again. Cancellation works during the wait. A timeout ends the run without executing any step. It never replays a partially executed graph. After launch the ordinary limits and per-step checks still apply.

For a nonzero setting, the plan and result include `capacity_wait_limit_ms`. The result also reports actual `capacity_wait_ms`, included in the elapsed time. The human summary shows a wait only when it occurred. Increase the wait only for a temporary shortage. A smaller worker may need a lower memory footprint or fewer threads.

After a step or test group finishes, its memory or task slots may still appear occupied. If the next step cannot fit, the scheduler runs smaller independent checks that fit first. When nothing can run, it samples again immediately and can spend up to two seconds waiting across all steps and test suites, always within their deadlines. Overlapping waits count once. The result includes `recovery_wait_ms` when it slept. Every launch still has to fit. A persistent shortage fails the affected branch. Suites keep completed results and label the groups they could not start. No command is repeated. This is separate from the optional wait before launch.

### Independent test groups

If a runner schedules its own files, [set its worker limit](test-execution.md#size-a-runners-own-worker-pool) with an environment variable or an `@workers` argument. The same mechanism works for any language whose runner accepts a count. On Linux, opt in to [adaptive sizing](test-execution.md#let-a-runner-learn-from-a-successful-run) for independent tests that spend time waiting. Keep CPU-heavy work separate. The first run uses ordinary sizing and later runs compare time saved with CPU consumed. When fewer workers run than expected, compare the plan’s `worker_limits` with `worker_pool.limited_by` on each step. [Read the reasons and compare two full runs.](worker-pools.md)

Use a [test suite](test-execution.md) to run independent test programs under one step. With a static list and no generator, groups can use memory already reserved by the step. Compare the [planned and actual reservations](test-execution.md#limits-and-timing) before increasing a cap. Give larger or smaller groups their own `memory_mib` to override `suite.case_memory_mib`. Check `peak_rss_kib` on Linux for the largest individual process in a group. Choose native runners, trusted commands or a mix of both. The scheduler learns group costs and can overlap waits within its CPU, memory and process budget. Create a fresh database or other input once. Writers receive independent writable copies. In a [mixed suite](test-execution.md#combine-readers-and-writers), groups can declare `fixture_access` to share a monitored input or skip it. Use `suite.fixture.read_only` for a [read-only suite](test-execution.md#let-readers-share-one-file). A [project fixture](test-execution.md#use-a-file-already-in-the-project) uses an existing reference directly. Check exact bytes with `expect_stdout`, or [check unordered records](test-execution.md#check-a-collection-without-sorting-it) with `expect_lines` or `expect_nul` when order is irrelevant. Repeated records still count. These [bounded comparisons](record-assertions.md#when-only-a-few-records-move) work with any program that produces complete records on stdout. [Compare time inside checks and whole runs](benchmarks/0.9.25.md#where-did-test-time-fall) before switching a test. The guide covers live counters, fixture sizing, reporters and discovery. [Compare execution](test-execution.md#reproduce-the-comparisons) using the project tests, Go standard library, or a database and file workload.

For a completed suite, [read the scheduling floor](test-execution.md#read-the-scheduling-floor) to see how much time a better order could possibly save with the same group durations. The console, Mac client and `--summary` show this alongside execution time.

For single-threaded groups, [compare CPU placement](test-execution.md#spread-independent-groups-across-cpus) with and without `suite.spread_cpus`. Leave this off for programs that need several CPUs or check the machine’s CPU count.

For output with known size and character or delimiter rules, [check the stream as it arrives](test-execution.md#check-properties-of-a-binary-stream) from any language. Set `expect_bytes` on a case with its length, the operations and the expected integers.

For deterministic command output, [compare binary stdout directly](test-execution.md#check-binary-output-directly). The worker reports the first differing byte without writing a second file or logging the payload. On the workstation `aos ci sdk` locates the [native comparison helper](test-execution.md#call-the-comparison-from-a-test).

For repeated unordered collections, [reuse a record index](record-assertions.md) with `aos ci assert-records COUNT MAX_MIB [--nul]` or `aos ci sdk --records-library`. Each comparison checks every occurrence, even if the previous output was identical.

When an exporter returns JSON and field order can vary, [check a complete document](json-assertions.md#one-document-per-command) with `expect_json`. A running test program can [reuse one reference](json-assertions.md#one-session-for-many-assertions) with `aos ci assert-json COUNT MAX_MIB` or pass `--sequence` for separate expected values. For frequent small comparisons see the [Linux SDK](json-assertions.md#in-process-checks-on-linux). All JSON checks require unique keys and preserve number spelling and array order.

JavaScript, TypeScript and Python tests can use the installed [JSON](json-assertions.md#javascript-typescript-and-python) and [record](record-assertions.md#call-from-the-test-process) modules directly. Run `aos ci sdk` on the worker to find them under `checks`. See [the binding comparison](benchmarks/0.9.13.md) and [time spent inside JSON and byte assertions](benchmarks/0.9.24.md) for measurements that separate work inside tests from process startup and setup.

### Disposable test data

A step can request a private working area for temporary files, for example `{"id":"db","argv":["python3","-m","unittest","test_ledger"],"memory_mib":256,"scratch_mib":32}`. This works for native runners and arbitrary commands. The estimate in MiB must be smaller than the step's total memory estimate (128 MiB if omitted). Include every simultaneous test in that estimate.

On Linux the queue has a private tmpfs capped at 5% of RAM. A foreground run can use an executable `/dev/shm`. The scheduler reserves at most a quarter of available command memory for these requests. If space is short, pressure is high or the mount is unavailable, the step gets a private directory on the system temporary filesystem. Check `scratch` in the step result for `tmpfs` or `system`. The estimate is a hint. Exceeding actual free space can fail a test. Agent OS never retries side effects on another filesystem.

Programs use `TMPDIR`, `TMP`, `TEMP` or `TEST_TMPDIR`. For a managed RAM directory, the JVM also gets `java.io.tmpdir` when no user JVM options are set. Tools can choose other paths. The working tree, build outputs, saved reports and absolute paths such as `/tmp/data` stay where the project puts them. The directory is removed on normal completion, failure and cancellation. The private mount disappears on worker restart.

Leave this option out for crash recovery, power loss, storage benchmarks, cross-filesystem rename tests and any test that depends on the real device. RAM can validate transaction behavior within the run but cannot demonstrate persistence after power loss.

Run `scripts/benchmark-tests /path/to/aos --trials 20 --commits 256` for an alternating SQLite comparison. Each trial commits transfers with full synchronization, exercises rollback, reopens the database, checks integrity and compares every row. The report separates loop time from whole-command latency and records the backend that actually ran.

For independent commands that can run beside a suite, see [when returning CPU slots helps](benchmarks/0.9.11.md#independent-steps-next-to-a-suite). For jobs doing several checks on each input, see [individual versus batched calls](benchmarks/0.9.10.md). For memory limits and early matches, see [group scheduling and search](benchmarks/0.9.9.md).

See [integer calculations inside tests and private storage costs](benchmarks/0.9.7.md), [record checks, JSON scanning and complete projects](benchmarks/0.9.6.md), [individual JSON checks and whole jobs](benchmarks/0.9.5.md) and [ordered output, repeated values and live result delivery](benchmarks/0.9.4.md). Compare [the planner and streamed assertions under CPU and memory limits](benchmarks/0.9.3.md) and [time inside tests, CPU placement and log writers](benchmarks/0.9.2.md). The [previous experiments](benchmarks/0.9.1.md) include Git checkout verification and compiler settings.

### How timing estimates help

Long downstream chains go first. `estimate_ms` takes precedence over observed times. Without either, the scheduler starts with 100 ms. After a successful full run, it can reuse smoothed timings on the same checkout and manifest. Up to 256 small records contain a key, costs in declaration order and the indices of commands or groups that spent most of their time waiting. Among eligible commands with equal downstream cost, a predicted wait can start first. A collision, invalid record or full cache only loses a hint. Timings never skip a test or certify a result.

An automatic compiler cannot usually add threads after startup. For a short group of independent checks at the end of the priority order, the scheduler compares their total known cost to the potential gain from one extra compiler thread. At `n` threads and estimated cost `T`, the ideal gain is `T / (n × (n + 1))`. It must exceed twice the cost of the group. Each additional thread also reserves 384 MiB and a task slot. Missing estimates, explicit CPU claims, dependency edges and locks keep a check out of that group. Tools and workloads vary, so measure before setting estimates.

An automatic suite can give an extra CPU slot back while its last groups are still running. This lets a short independent check start sooner. The scheduler still checks available resources, locks, dependencies and deadlines. If only those checks stand between a preferred build and an extra CPU it can use, the scheduler runs the checks together as capacity permits, then starts the build. See [when slots return](test-execution.md#limits-and-timing).

## Select work after an edit

```sh
aos ci plan --base origin/main
aos ci run --base origin/main --summary
```

By default CI runs every step. With `--base`, `inputs` lists literal project files or directory prefixes. Steps without declarations always run. The selector adds downstream consumers and all prerequisites. It considers the staged and working tree differences against the resolved commit, plus non-ignored untracked files. Missing history, incomplete inspection, no changes, an unknown path or changed CI configuration expands the run to the full graph. Inspect `scope.omitted` and `scope.full`. Keep release checks on the full graph. Missing dependencies in a project's declarations can make a subset incomplete.

`aos ci run --expect SHA256` checks the digest from `aos fingerprint` before and after the run. Queued CI always pins a digest, requires a Git-visible manifest and runs the full graph. Review the [fingerprint limits](checks.md#pin-a-test-to-an-edit). Ignored dependencies, generated files, environment variables, external services and concurrent edits that are undone during a run remain outside the guarantee.

## Prepare a proposed edit

For a deterministic build with explicit inputs, an agent can compile a proposed change while the user reviews it. The source checkout stays untouched. This is most useful when review and compilation can overlap.

```json
{
  "version": 1,
  "steps": [
    {
      "id": "compile",
      "argv": ["cc", "-O2", "main.c", "-o", "artifact"],
      "prepare": {"sources": ["main.c", "input.h"], "toolchain": "gcc-13-sdk-v1"}
    },
    {"id": "verify", "argv": ["@artifact:compile"], "after": ["compile"]}
  ]
}
```

```sh
aos ci prime --patch < /tmp/reviewed-edit.json
aos patch --apply < /tmp/reviewed-edit.json
aos ci run --summary
```

Use the same SHA-checked [multi-file edit](agent-workflow.md) for preparation and publication. Keep the patch outside the checkout and store private edits in a directory accessible only to you. Only apply the edit after review. `aos ci prime` without a patch prepares current inputs. It runs build commands at reduced CPU priority and never runs downstream tests. `aos ci run --fresh` ignores artifacts and learned timing records.

A prepared step is an independent command with a fixed thread count. It runs in a temporary directory with copied sources, a clean environment and temporary home. It must produce one regular file named `artifact` of 1 byte to 64 MiB. A direct dependent can reference it as a complete argument. Limit the graph to 256 Git-visible prepared files of up to 512 KiB each and 32 MiB total.

The key covers paths, source bytes, executable bits, compiler bytes, arguments, selected environment, project identity, Agent OS version, platform, package database metadata and the toolchain label. **Change the label when an external header, SDK, plugin or dependency changes.** Avoid this feature for time-dependent, secret-dependent, network-dependent or otherwise non-reproducible commands. The temporary directory is a build convenience. It provides no isolation against malicious code.

The private cache lives in `$XDG_CACHE_HOME/agent-os/ci-v1` or `~/.cache/agent-os/ci-v1`, outside the project. Concurrent builds can share one publication. A hit is restored to a distinct inode, reflinked where supported, and checked by digest. A corrupt entry causes a rebuild. The retention target is at most 256 artifacts and 512 MiB, shrinking with free space. Every selected test executes again. A cache writable by the same workspace account cannot provide an independent security attestation.

## GitHub Actions

The [composite action](../action.yml) runs on the runner selected by the workflow. A minimal step after checkout is `uses: Clensh/Agent-Operating-System@v0.9.30`. Pin the reviewed release commit for a fixed production workflow. Install the project's toolchains and dependencies first. The action accepts an explicit `binary` path or uses `aos` on PATH. Either choice skips the download workspace and can run with an unavailable `RUNNER_TEMP`. With neither, Linux x86-64 and ARM64 runners need Python 3.12+, curl and OpenSSH. The action fetches a [signed command index](releasing.md#build-and-promote) from the release tag, then the compressed CLI and native test adapters for the runner’s architecture. It checks the pinned signer, version, expiry and full commit ref when supplied. It verifies the download size and SHA-256, bounds decompression, requires the complete file set and checks every native file’s architecture. It checks the CLI’s SHA-256 before granting execute permission. Temporary files disappear when the job ends.

If the pin has expired, update it or supply a verified binary. On other platforms, supply an executable built for the runner. The standalone command runs the project tools already on the host. If you supply your own executable, keep its matching `os/runtime/ci` directory next to `bin` to use the native adapters.

To use the verified CLI from later steps, [set `setup-only: 'true'`](ci-exec.md#use-a-signed-linux-command-in-github-actions) and read the `binary` output. That mode runs no tests by itself.

The optional `base` input needs the relevant Git history. Leave it empty for a complete run. The [repository workflow](../.github/workflows/check.yml) builds this checkout's engine on a GitHub-hosted runner and exercises [its own pipeline](../.aos/ci.json) with read-only repository permissions. Keep untrusted contributions on disposable runners. See [GitHub's self-hosted runner guidance](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners). No public webhook or persistent GitHub Actions runner is required on the workstation.

## Measure your own machine

Run `./scripts/benchmark-ci /path/to/aos --slots 2 --trials 20 --mib 160`. Choose a slot count your machine can sustain. Choose a temporary filesystem with the same characteristics as the checkout. The command uses disposable projects, rotates the first case, checks results, includes process startup and excludes one warm-up per case. It measures equal CPU work, uneven shards, cold compilation versus verified preparation, and a Make build with an independent check. Run `./scripts/check-coexistence /path/to/bin/aos` as a workstation user to check filename lookup latency under CPU load with a temporary worker. Add `--installed` on an idle test machine to submit one real job and retain its result in the queue. The [measurements](performance.md) report both preparation cost and remaining wait.
