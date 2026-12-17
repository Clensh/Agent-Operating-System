# Speed up the work inside a test run

Start with `aos ci run` in a trusted checkout. Find the longest step and compare elapsed time, available CPU measurements and individual group timings. Run a second time to see whether learning the order helps. Keep the same assertions, inputs, build settings and resource limits when comparing schedulers.

| What takes time | What to try | How to check it |
| --- | --- | --- |
| A test runner starts too many processes | [Size its own pool](#size-a-runners-own-worker-pool) | Compare time, memory pressure and failure counts for the same files. |
| Independent binaries waiting behind each other | Put them in a `suite` | Compare time to the last result with a fixed worker pool. |
| Single-threaded groups slow down when they run together | Compare [CPU placement](#spread-independent-groups-across-cpus) with ordinary scheduling | Keep the group limit fixed. Compare CPU, elapsed time and the longest group. |
| A slow setup repeated by every integration test | Build one fresh fixture and give writers private copies | Include fixture creation, copying and cleanup in wall time. |
| Several programs read the same large file | Set `fixture_access` to `read_only` for those groups, or `suite.fixture.read_only` for the whole suite | Check `shared`, `copies` and whole-run CPU time. |
| Parsing JSON outputs repeatedly to compare a snapshot | [Check JSON against one reference](json-assertions.md) when field order can vary | Measure each assertion including the reply. Compare whole runs and check a deliberately changed value. |
| Scanning private byte arrays inside tests | [Use the byte SDK](native-bytes.md) for exact integer reductions | Compare the existing implementation with the adapter, including small buffers, callbacks and failures. |
| Sorting just to check the contents of a collection | [Check program output](#check-a-collection-without-sorting-it) or [compare buffers in process](record-assertions.md) with duplicate counts | Include the index build and process CPU alongside execution. |
| Temporary files and database syncs | Opt into `scratch_mib` for disposable data | Check the actual backend and run persistence tests on real storage. |
| A single CPU-bound function | Profile the function, choose a better algorithm or optimize the hot dependency | Measure CPU time for that named test and the extra build cost. |
| A large compile before the first assertion | Capture test binaries once in discovery, or [prepare a build](ci.md) | Report the build and execution intervals separately. |

When several checks need the same data, [compare separate and combined calls](benchmarks/0.9.10.md). The [byte measurements](benchmarks/0.9.7.md) compare whole jobs, individual operations and CPU time against both ordinary typed array reductions and indexed loops. The [record measurements](benchmarks/0.9.6.md) compare a reusable index with both sorting and counting in eight languages. The [JSON measurements](benchmarks/0.9.5.md) separate time inside each assertion from whole processes and complete jobs. The [ordered output measurements](benchmarks/0.9.4.md) compare identical programs across releases, including time inside the producer. The [17-language comparison](benchmarks/0.9.3.md) separates startup, verification and the effect of running more commands under the same memory cap. See the [placement and output comparison](benchmarks/0.9.2.md) for a 214-test workload and two upstream language suites. See the [210-test breakdown](benchmarks/0.9.1.md) for time inside tests, CPU cost and cases where the batch finished sooner but individual checks took longer. The [0.9.0 measurements](benchmarks/0.9.0.md) include cross-language comparisons and fractional CPU quotas.

## Compare the same work

1. Use the same physical machine and record the CPU quota, memory limit and other jobs. Run `aos resources` inside the test environment. Check the commit, lockfile, compiler or runtime version and browser builds in both environments. A guest can see fewer resources than the PC hosting it.
2. Keep the runner’s original worker counts, timeouts, instrumentation and isolation for the first comparison. Time the test command separately from installation. Also time the whole `aos ci run --fresh` invocation to include scheduling and teardown. Project build caches and operating system caches can still be warm.
3. Match test identities, exits, failed files, failed cases, errors and skips. Count file-level hook failures even when every assertion passes. Mark interrupted runs as incomplete. A timeout gives a lower bound on the time needed to finish.
4. Change one setting, alternate which configuration goes first and record every result. Compare median elapsed time, total CPU and time inside each test. A shorter wait can cost more CPU. Adding up concurrent test durations can exceed the elapsed time.

The [Python, Rust and Node comparisons](benchmarks/0.9.19.md) show when extra workers help and how to measure the cost. The [Vitest and numerical examples](benchmarks/0.9.18.md) compare specific settings under fixed CPU and memory limits.

## Size a runner’s own worker pool

Use `worker_pool` when one command distributes tests to workers. The runner can take its limit from an argument or a project variable. Confirm the runner uses that limit. For example, a project can configure Vitest’s `maxWorkers` from `process.env.UNIT_TEST_WORKERS`.

```json
{
  "version": 1,
  "steps": [{
    "id": "site",
    "argv": ["npm", "test"],
    "memory_mib": 896,
    "worker_pool": {"env": "UNIT_TEST_WORKERS", "worker_mib": 448, "max": 4},
    "report": "vitest"
  }]
}
```

Here the first worker, coordinator and temporary data share a reservation of 896 MiB. A second worker brings the estimate to 1,344 MiB. Each additional worker costs one CPU slot, one command slot and another 448 MiB. Start with a conservative estimate that includes child processes. Check `thread_plan` and `memory_plan_mib` in `aos ci plan`. Resource pressure or other work can reduce the launch count. Check `worker_pool.workers` in the result for the value actually passed to the command.

- Use one `argv` test command with `memory_mib`. Omit `threads` or use `"auto"`. Keep `max` between 1 and 64. For `env` use a project variable of up to 64 uppercase letters, digits or underscores starting with a letter and ending in `_WORKERS`. A smaller inherited positive integer wins. Invalid inherited values stop planning.
- For phases that never overlap, such as two Vitest projects with distinct group orders, `"env":["UNIT_TEST_WORKERS","BROWSER_TEST_WORKERS"]` selects one count for both. Use up to eight distinct variables. The smallest inherited limit applies to every phase. Use the largest memory estimates across phases. If the phases run together, split them into separately budgeted steps.
- To give each sequential phase its own ceiling, pass `"env":[{"name":"BUILD_WORKERS","max":2},{"name":"TEST_WORKERS","max":6}]` with `"max":6`. Every phase needs a distinct name and a positive maximum within the pool maximum. Each lower inherited limit applies to its own phase. Use the largest per-worker memory, task and CPU costs at the pool level. A lighter phase can declare smaller [memory and task estimates](worker-pools.md#when-phases-need-different-resources). Leave `adaptive` off. A combined duration cannot describe how each phase uses the CPU.
- `AOS_THREADS` gives the peak worker count. Each variable receives the smaller of this count and its own limit. With individual ceilings, inspect `worker_pool.phase_workers` for the numbers sent. Agent OS sets inner compiler and numerical library thread hints to one. The command owns its process pool for the whole run. It cannot borrow extra slots on a wait. These are estimates and hints. They cannot enforce a limit on software that ignores them.
- Use ordinary steps for commands that need parallel library kernels in each process. Use a `suite` to launch separate commands. When the application runs several pools at once, budget for all of them or split the work into distinct steps.
- Optional `report` on a single `argv` step accepts the same names as a suite case. The command must exit successfully and report a positive test count. The result contains `reported_tests`. Without `report` the exit status determines success. For built-in runners keep their native checks, or request a reporter on a suite case.

### Let a runner learn from a successful run

For independent tests that spend time waiting, try `"worker_pool":{"max":4,"worker_mib":160,"worker_tasks":32,"adaptive":true}` with an `@workers` argument. Include every child process and thread in the task estimates. Set the first worker's memory and coordinator costs separately. Leave out `worker_millicores`. Keep `max` safe even when all workers wake up at once.

A full Linux run can teach a different worker count. Compare `aos ci run --fresh` with `aos ci run`. Check the planned and actual widths, elapsed time, total CPU and test identities. The scheduler can try a pair on half a CPU or more, keep a proven width through short CPU bursts and reduce concurrency after small gains. See [how to choose a pool and read its limits](worker-pools.md) for a complete example and thresholds.

#### Check learning with an independent test suite

The [CPython benchmark](../scripts/benchmark-pools) runs the interpreter’s own tests. Use a disposable Linux environment without network access, a non-root account and CPython 3.12 with its regression test package. The driver requires a private cgroup v2 with a quota of 0.25, 0.5, 0.75, 1, 1.5 or 2 CPUs, readable pressure counters and enough memory and task slots for the workers. Those quotas reproduce the experiments. Agent OS also supports other capacities.

```sh
python3.12 -IB scripts/benchmark-pools /path/to/aos --direct --rounds 4 > pools.jsonl
```

The first line for each workload records a training run. Each round then compares ordinary Python, a fresh CI run and CI with history. The order reverses in alternate rounds. Use `--kind blocking` for tests that wait on queues, timers and child processes, or `--kind compute` for the CPU-heavy modules.

Compare `wall_us` across complete runs and `group_us` for CPU cost. Check `workers`, `prior` and `policy` to see the applied limit. Check `observed`, `measured` and `spare` for the new observation. Add `--junit` to have Agent OS verify the XML on CI runs. The driver reads the JUnit output after each command and rejects a different module list, test count, test name or skip status. Each training row has a sorted list of hashed names and skip flags in `identities`. Every row reports durations in microseconds in the same order in `times`. Combine repeated names or omit them from individual comparisons.

### Pass the worker count on the command line

Omit `env` and include `@workers` once in `argv`. Agent OS substitutes the number it can admit just before starting the process. This example starts a test binary produced by `rustc --test`.

```json
{
  "id": "contracts",
  "argv": ["./contracts-test", "--test-threads=@workers"],
  "memory_mib": 192,
  "worker_pool": {"max": 8, "worker_mib": 64},
  "report": "libtest"
}
```

You can also put the count in a separate argument, as in `["pytest","-n","@workers","--color=no"]` with pytest-xdist. Use the runner's own option for the work you want to overlap.

| Runner | Argument | Unit of parallel work |
| --- | --- | --- |
| Node test runner | `--test-concurrency=@workers` | Test files with process isolation |
| Vitest | `--maxWorkers=@workers` | Test files in a pool |
| Playwright Test | `--workers=@workers` | Runner workers |
| Go test binary | `-test.parallel=@workers` | Tests marked parallel |
| Rust libtest | `--test-threads=@workers` | Concurrent tests in one process |

- Use a separate `@workers` or a flag such as `--jobs=@workers`. The token cannot replace the executable or appear inside a path or script. There is no shell expansion. With `env` set, all `@workers` text stays literal.
- `worker_pool.argument_index` identifies the argument, counting the executable as zero. Check `worker_pool.workers` for the number sent. A runner can still choose fewer workers. Check the actual concurrency and any project-specific overrides.
- Some tools have multiple pools. A flag that limits workers in one test binary can still leave the build system free to launch several binaries. Size those limits separately. Preserve isolation and check for tests sharing fixed ports, directories or process globals before increasing concurrency.

### Overlap workers that spend most of their time waiting

Start with the default of one CPU per worker. On a group of independent tests, measure peak memory, task count and CPU time including child processes. If most time goes to timers or I/O, you can reserve part of a CPU per worker and use the spare time to run more files. Keep CPU-heavy groups on whole CPUs. Use separate steps when the two kinds of tests have different needs.

```json
{
  "id": "local-browser",
  "argv": ["npm", "test", "--", "--project", "browser"],
  "memory_mib": 720,
  "worker_pool": {
    "env": "BROWSER_TEST_WORKERS",
    "max": 4,
    "worker_mib": 480,
    "worker_millicores": 500,
    "worker_tasks": 96
  },
  "report": "vitest"
}
```

This example assumes the project reads `BROWSER_TEST_WORKERS` and each worker runs one independent file at a time. Two workers need 1,200 MiB, 192 available task slots, two command permits and one CPU. Four need 2,160 MiB, 384 task slots, four permits and two CPUs. The first worker must fit on its own. Increase the estimates to cover the controller, peak browser processes, threads, short bursts and any other children. A Linux task includes a thread. Confirm the limits with `aos resources`. Leave room for other jobs.

- `worker_millicores` accepts 250 through 1000 per worker. The scheduler uses the exact available CPU quota, including fractional capacity. This reservation disables rounding and borrowing. A worker can consume more CPU than estimated. Watch for slower individual tests, contention and deadline failures.
- `worker_tasks` is a positive integer. Its default is one slot. Include the parent in this estimate or set `coordinator_tasks` separately. Each extra worker costs another `worker_tasks` slots. In the result, check `worker_pool.reserved_tasks` and `worker_pool.reserved_millicores` when using these options. They are totals for the pool.
- If one large coordinator manages many small workers, `coordinator_tasks` reserves its tasks once. Supply both estimates as positive integers. For example, 40 coordinator tasks and 80 per worker use 120 slots for one worker and 360 for four. Keep headroom for short bursts between observations.
- The worker count stays fixed for the command. Split only groups that can run independently. Keep the project's process isolation and test deadlines. Compare the full file inventory and all reported outcomes after splitting. The scheduler cannot validate a runner's selector syntax or detect duplicate tests that replace missing tests.

### Share Node compilation within one command

A runner that launches a fresh Node process for every file may compile the same libraries hundreds of times. On supported Node versions, set `"node_compile_cache": true` and `"scratch_mib": 64` on an `argv` step to let children reuse V8 bytecode. The setting is independent of `worker_pool`. It leaves file isolation, the test list, retries and timeouts with the project. Every run starts with an empty private directory, including runs without `--fresh`. The runner removes that directory when the step ends. Include both scratch files and bytecode in the estimate. [Node’s compile cache](https://nodejs.org/api/module.html#module-compile-cache) can cost time on the first load.

Only enable this on a trusted command whose children can safely share a writable cache. Keep it off for coverage, profiling, debugging, memory or storage isolation checks and tests of the module loader. V8 coverage can lose precision when loading cached code. The planner refuses conflicting Node settings and obvious instrumentation flags. It cannot see what a project script will enable internally. The result field `node_compile_cache` indicates that Agent OS supplied a directory. It does not prove a cache hit. Older runtimes can ignore the setting.

## Independent groups in any language

This example belongs in `.aos/ci.json`. The project owns the program names and arguments. Only declare groups independent if they can overlap and run in either order.

```json
{
  "version": 1,
  "steps": [
    {
      "id": "test",
      "threads": "auto",
      "memory_mib": 768,
      "suite": {
        "case_memory_mib": 192,
        "max_parallelism": 4,
        "cases": [
          {"id": "api", "cwd": "api", "runner": "python", "report": "unittest"},
          {"id": "web", "cwd": "web", "runner": "node", "report": "tap"},
          {"id": "codec", "argv": ["./build/check-codec", "--all"], "estimate_ms": 1800}
        ]
      }
    }
  ]
}
```

- A group has a unique `id` of 1–48 ASCII letters, digits, dots, underscores or hyphens. The names `.` and `..` are reserved. Give it one [native runner](checks.md) or an `argv` array. `cwd` is relative to the suite directory and must stay inside it.
- A group is one independently scheduled unit. It can contain many tests. Keep shared fixtures, ordered tests, global resources and process-scoped hooks in one group. Put dependencies in separate steps with `after`. Use `exclusive` on steps that share a writable build tree. Private temporary directories do not isolate source files, ports, services or accounts.
- A group inherits the step deadline. Its optional `timeout_ms` can shorten it. An explicit `estimate_ms` takes priority over history. Both values accept 1 through 14,400,000. The pipeline deadline always applies.
- `report` accepts `libtest`, `unittest`, `tap`, `pytest`, `vitest` or [JUnit XML](junit.md) with `junit`. A requested summary must be present. The suite rejects an aggregate reported count of zero. Libtest, TAP, pytest, Vitest and JUnit count passes. The unittest reporter reports tests run, which can include skips. Counts from different reporters have different meanings. With no reporter a successful command supplies only an exit status and any native runner checks.
- Every group runs on every full invocation unless cancelled, blocked by a failed prerequisite or prevented by a limit or error. Failures do not suppress independent siblings. A failed suite blocks its dependent steps. Timing hints can change order and overlap. Every scheduled group still runs.

### Require an exact count

When a job runs a fixed set of tests, replace `"report":"pytest"` with `"report":{"format":"pytest","expected":42}`. This works on a single `argv` step or a suite group with any supported reporter. Use a positive integer and the reporter's counting rule above. Both smaller and larger totals fail. Leave this option out for jobs whose test list changes normally.

With Vitest you can also check file and test totals. For example, `"report":{"format":"vitest","expected":42,"files":7,"listed":45}` requires 42 passes and 45 tests in seven files, including all skips, todos and expected failures in the 45. A count mismatch preserves the Vitest breakdown and withholds `reported_tests` for that command. Check identities separately when the same count could represent different tests.

### Verify JUnit results

For a runner that can write [one JUnit XML file](junit.md), request `"report":"junit"` and supply `@junit` in the runner’s output argument. To verify identities, include `inventory_sha256` alongside `format` and `expected`. The digest covers duplicate cases and skip status, independent of order and duration.

### Verify Vitest results

Use `{"id":"frontend","argv":["npm","test"],"report":"vitest"}` when `npm test` calls `vitest run`. Use a single invocation with Vitest’s default terminal reporter. You can also use this reporter on an individual command step. Agent OS checks file totals, test totals, start time and duration. Any reported unhandled error, type error or leak fails the run, including when a wrapper returns zero. It recognizes the performance advice that Vitest 5 can append. It requires a passing file and a passing test in that group. The count excludes expected failures, skips and todos. The `vitest` object preserves file and test counts independently, including when a failed hook leaves all assertions green. The console, Mac and `--summary` show separate failure counts. If present, `test_percent` gives Vitest’s share of tracked time in tests. Concurrent work can overlap, so use the command’s elapsed time for wall-clock comparisons.

An unsuccessful exit fails the group even if Vitest printed a successful summary first.

For a single `argv` step with `"report":"vitest"`, live progress shows how many file reports have appeared on stdout and how many tests they list. If the run ends without a complete summary, `vitest_partial` preserves those observations. The Mac CLI prints a progress line when the file count crosses a power of two, when the first failed file appears or when output reaches a limit. An interrupted run still fails. Only the complete summary can supply `reported_tests`.

The counters describe lines from the reporter. A retry or a test that prints a matching line can add another observation. A quiet reporter may omit files. The reader examines the first 512 KiB and skips lines longer than 1 KiB. Check `limited` for either limit. The record contains counts and file timings in milliseconds. Concurrent file times can overlap. Use elapsed time to compare runs.

The parser supports plain and colored Vitest 5 output. Use `--no-color` when another tool decorates the logs. For per-test durations you can also add `--reporter=default --reporter=json --outputFile.json=results.json`. The parser accepts one final JSON file notice with an absolute path ending in `.json`. Only the terminal summary contributes counts. Agent OS never opens the file from that notice. Store it privately and check test identities separately. Omit `report` for watch mode or other trailing output. If you run Vitest in a suite, reserve enough memory for the entire worker pool in that group. Avoid scheduling several full pools on top of each other.

### Verify pytest results

For one group, use `{"id":"linear","argv":["python3","-m","pytest","-q","--color=no","tests/linear"],"report":"pytest"}`. The runner reads the final nonempty stdout line of a normal or quiet terminal summary. It counts only the `passed` field. Skips, expected failures, unexpected passes, deselections and warnings do not add to that count. An unsuccessful exit fails the group independently.

Use one pytest invocation per group. Avoid `-qq`, custom result formats and printing extra lines after the session summary. If a plugin changes the format, omit `report` and check the plugin output separately. The reporter expects trusted commands and plain text. It cannot authenticate output generated by a test program.

### Discover groups without guessing filenames

Replace `cases` with `"discover": ["./scripts/test", "--groups"]` for this repository’s [example](../scripts/qa/test_groups.py). Discovery runs once per suite, only during execution. Standard output must contain a UTF-8 JSON array with the same shape as `cases` and fit in 1 MiB. Send diagnostics to standard error. All entries are checked before any group starts. Use up to 4,096 groups in a suite and 16,384 across the pipeline. An empty list, duplicate ID or invalid path fails the suite.

The example asks Cargo for its test executables, runs each executable once and keeps Python discovery together. It targets this project's conventional test binaries. Projects with doctests, custom harnesses, target runners, generated environment variables or ordering requirements should preserve their own native invocation and verify coverage before switching.

### Limits and timing

`case_memory_mib` estimates a group's peak working memory. Include its descendants. The step must have room for one group and any scratch reservation. Agent OS also accounts for extra thread reservations, the machine's live memory and process headroom and the graph-wide command limit. Estimates guide admission. The worker's kernel limits apply to all its children together.

Use `memory_mib` on an individual group when its footprint differs from `case_memory_mib`. For example, a suite with a 160 MiB group budget can run a 120 MiB parser and a 40 MiB check together, even if a second 120 MiB parser is next in line. The first fitting group in priority order runs. Memory returns when that group finishes. Results stay in manifest order. The same field works in discovery output. Every group must fit individually with the shared data, scratch and its own comparison buffer. Only groups comparing records or JSON reserve that stream buffer.

The [scheduling comparison](benchmarks/0.9.9.md#sharing-a-memory-budget) shows when these estimates helped and when the original manifest was faster.

With overrides, a static plan shows `suite.group_memory_mib` with the minimum and maximum group estimates. A local run reports each estimate and `suite.peak_group_mib`, the largest simultaneous sum including stream buffers. This is reserved space. For measurements on Linux, look for `peak_rss_kib` on group results or the slowest group. It records the largest single process in the [waited process tree](https://man7.org/linux/man-pages/man2/getrusage.2.html). Multiple processes can use more memory together. Leave headroom for those processes and input variation. Missing measurements are omitted.

For a static list with no fixture command, the scheduler subtracts scratch and shared comparison memory once. It charges another group only for the memory beyond the amount already reserved. A 260 MiB step with 32 MiB of scratch can run two 64 MiB groups without another memory reservation. This still requires a second CPU slot, process slot and command permit. If a compiler cannot expand, the scheduler checks whether a smaller group fits. Discovery and fixture commands can launch a compiler, so they keep the 384 MiB allowance per extra thread.

Inspect `thread_plan` and `memory_plan_mib` by step ID in `aos ci plan`. A run records `threads` and `reserved_mib` on each started step. These values describe the launch. Check `suite.peak_parallelism` for actual overlap. With fixed integer `threads`, the total group budget stays within the declared step memory. Account for all workers when specifying it.

After discovery and fixture creation, an automatic suite can return extra CPU and task slots to the graph. The upper bound is the number of running groups plus the groups that could still run side by side, capped by the suite's permanent limit. Five pending writers with one available private copy count as one possible simultaneous writer. A temporary dip in available memory never lowers this permanent bound. The step retains its memory reservation, its first command slot and any exclusive lock until it ends. A dependent step still waits for success. Fixed widths stay reserved.

For example, consider a two-CPU suite with one long group and one short group. When the short group ends, an independent check can start on that CPU before the long group finishes. Look at the graph's `peak_parallelism` for concurrent steps and the suite's `peak_parallelism` for concurrent groups. Plan waves assume equal durations and cannot show these early starts. See [whole-job and individual-test timings](benchmarks/0.9.11.md#independent-steps-next-to-a-suite).

Suites use whole thread slots and default to automatic allocation. Every group receives a one-thread hint for common tools. Programs can override hints. When every allocated slot is occupied, the scheduler can expand in increments of roughly half the current width with 21–78% CPU usage. Ordinary growth stops at three groups per available slot. At 20% or less it can double the width, up to four times the initial allocation. The graph, suite, task and memory limits still apply. At 95% or more it retires extra slots as running commands finish.

Low CPU usage can also mean the process is ready to run and waiting its turn. When [Linux CPU pressure](https://docs.kernel.org/accounting/psi.html) shows runnable stalls during more than 20% of the sampling interval, Agent OS suspends expansion based on CPU usage alone and keeps at most one extra group per available slot. A mixed suite can start one last group if the pool was full, usage was at most 78% and exactly one group would otherwise have to wait. It must already have passed both a measured low-CPU group and a group outside that class. This rule never bypasses the configured concurrency or resource limits. If the counter resets or disappears, the affected interval cannot authorize growth. Hosts without that counter use CPU accounting and quota checks when available.

The scheduler checks recent [full-stall time](https://docs.kernel.org/accounting/psi.html) when the ten-second I/O average is still elevated. If the average is over 5% and at most 10%, the worst recent stall across the host and enclosing cgroups determines the ceiling. At most 2% allows ordinary scheduling, up to 20% allows at most two groups and higher stalls keep one. The same wait can appear in several counters, so the scheduler takes their maximum. It keeps the pressure cap when observations reset or are missing. Sustained pressure and throttling inhibit ordinary expansion. Running commands finish normally. Use `adaptive: false` or an explicit integer `threads` to disable lending. Set `max_parallelism` in the suite to cap overlap at 1–64 groups.

When other graph steps are active, the suite measures CPU usage against its own reservation. When the last competing step finishes, the scheduler wakes the remaining suite and starts a fresh CPU sample. The first check takes 25 ms. The same short window follows a handoff between serial groups so a CPU-heavy predecessor cannot hide a wait in the next group. When a group finishes while extra slots are active, the scheduler also brings the next check forward to the 25 ms mark. Further checks take 40 ms after growth, 100 ms while reassessing overlap or contention, and up to 250 ms at steady load. It still checks the graph limit, suite limit, available memory, task slots and pressure. A step that started with one thread can therefore use a second core without restarting the current test or waiting for it to finish. Explicit limits take precedence.

For example, after a checksum stage the next commands might wait for a pipe timeout. A completely occupied multi-slot pool at steady load takes a short CPU reading when a group leaves. Several exits can share that reading. If replacement work uses at least 95% of the reserved CPUs, the next full resource check keeps its original deadline. Otherwise that check can happen early. It still has to confirm spare capacity, including memory, process and pressure limits. A missing CPU reading or a move between cgroups breaks the interval. Two readings in the new group are needed before its spare CPU can support growth.

On x86-64 and 64-bit ARM Linux, a command can report `cpu_us` and the corresponding whole `cpu_ms`. Agent OS reads the command's [user and system time](https://man7.org/linux/man-pages/man2/getrusage.2.html) on the existing process wakeup using [waitid with WNOWAIT](https://man7.org/linux/man-pages/man2/waitpid.2.html). This includes children it waited for. The normal wait still determines the exit status. Overlapping siblings have independent measurements. A short race at exit can leave the CPU reading absent. A reading can also precede the last CPU charges during [Linux exit processing](https://github.com/torvalds/linux/blob/v6.8/kernel/exit.c#L837-L867). Treat it as a scheduling estimate. A multi-command group reports a total only when every command has a measurement.

When the precise system call is unavailable, Linux can read [user and system ticks](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html) after an [exit notification](https://man7.org/linux/man-pages/man2/pidfd_open.2.html) for commands still active at 40 ms. These coarser observations have only `cpu_ms`. Missing values mean unmeasured. Parallel children can consume more CPU time than wall time. CPU used by the worker itself for copying, logging or comparing output is separate from the child's charge.

A group can earn an extra slot on the next run when it spent at least 80% of its time in the commands and used at most 20% of that command time on CPU. With precise timing this requires at least 8 whole milliseconds in the commands, a positive CPU charge and a voluntary context switch. With coarse ticks the minimum is 100 ms. Output comparisons never supply wait predictions. The scheduler pairs up to one known waiter per reserved slot, including pairs of independent waiters. It keeps longest-first order inside each class. When a prediction fails, it revokes that extra capacity and restores the original priority among runnable groups. It never interrupts or reruns a group to fix a prediction.

A full pool with measured spare CPU and no contention can grow from the number of running groups, including the predicted pairs it just measured. The next check moves back to the short sampling interval as those groups finish. Normal pressure, task, memory, copy and concurrency limits still apply.

At one CPU or more, missing measurements, memory or storage pressure and sustained CPU throttling suspend pairing. A brief throttle affecting at most 5% of the sampling interval still permits a predicted pair. Any throttle prevents ordinary expansion.

At 250–999 millicores, a suite starts serially. It can overlap waits after a successful run identified at least two of them. Every remaining group must be a known waiter, including running groups and writers queued for a file slot. A new measurement of that phase must confirm spare CPU. The scheduler aims for 60% of the quota to leave room for simultaneous wakeups, with at most four groups. It withdraws the extra slots at 70% usage, on contention, throttling, pressure, missing CPU data or a missed prediction. Running commands finish normally. Smaller quotas stay serial.

A busy process can spend most of its time paused under a small quota. Before learning a wait below one CPU, the worker discounts the larger of the cgroup's throttled time and runnable stall time. The two counters can overlap, and other processes in the cgroup can make this estimate conservative. Displayed durations always include the full elapsed time.

Graph, memory, process and suite limits always apply. `--fresh` ignores history. An explicit thread count or `adaptive: false` disables extra concurrency.

The JSON result includes `suite.discovery_ms`, `execution_ms`, `peak_parallelism`, `adaptive_increases`, `paired`, `io_recoveries`, `slowest`, `first_failure` and a `results` array in declaration order. Group `elapsed_us` includes process time, private copies and teardown. Summing overlapping durations overstates wall time. `--summary` prints the major intervals. For a queued job, **Jobs** shows running groups, elapsed time, available worker metrics and a bounded private log. Running output is transient. Final diagnostics give failed groups priority. If a group fails, the console and Mac client show the first failure observed even while other groups are running. The shared progress feed carries the group ID. Command output is available separately in the selected job.

### Read the scheduling floor

After two or more groups finish with no skips, `suite.lower_bound_us` estimates the best possible schedule **with the same measured group durations and the same limits**. Compare it with `suite.schedule.execution_us`. If a run took 600 ms and the bound is 550 ms, a different order alone could save at most 50 ms under those assumptions. It might save less. A different input, cache state or combination of concurrent processes can change the times themselves.

`suite.schedule` explains the calculation. The largest of these bounds wins.

- `longest_us` is the duration of the longest group.
- `slot_floor_us` divides the total duration (`work_us`) by the maximum simultaneous groups (`ceiling`), rounding up. `base` gives the initial reservation. Live pressure or busy siblings may prevent a run from reaching the ceiling.
- With different memory costs, `memory_floor_us` accounts for the time each group reserves RAM. It also checks groups too large to overlap. For example, each group needing more than half the budget has to run separately from every other group that large.
- With a private-copy limit, `copy_floor_us` divides the time spent by groups holding those slots by their number of slots. Sharing a read-only fixture can change this limit.
- `whole_group_floor_us` accounts for indivisible groups. Three 100 ms groups need at least 200 ms on two slots, even though their durations add up to only 150 ms per slot. The calculation also checks longer prefixes and respects memory and private-copy caps.
- `conflict_floor_us` adds durations that cannot overlap. With 160 MiB available, a 120 MiB group cannot run alongside a 72 MiB group. In suites with different memory costs and at most 128 groups, the scheduler can combine such conflicts with a single writable-copy limit. Both additional fields appear only when they exceed `longest_us`.

The lower bound excludes discovery and fixture creation. It includes a group's own setup and cleanup. It cannot establish the processor's maximum speed or how quickly a different implementation of the same test could finish.

#### How the scheduler chooses an order

By default the longest groups start first (`longest_first`) and ties keep their original order. Active wait predictions take priority (`wait_pairing`). With complete `estimate_ms` values or timing history, the scheduler can test two other orders.

- `resource_first` starts groups with the fewest slots available under memory and private-copy limits.
- `conflict_first` favors groups with the fewest compatible partners. With two slots and 160 MiB available, starting the 40 and 72 MiB groups together can leave the 88 and 120 MiB groups to run one at a time. Pairing 120 with 40 leaves 88 and 72 free to overlap.

A replacement must save at least 5 ms and 5% of the original prediction at the initial width and show no loss at any other possible fixed width. `longest_first_ms` and `predicted_ms` show the original and selected estimates. The second order must also save at least one round when all groups are assumed to take the same time. `prior_waves` and `predicted_waves` compare that round count with the best previous order.

With no timings at all, `conflict_waves` requires at least 20% fewer rounds. It also checks each group in turn at zero, half, twice and four times the common duration, rejecting any loss at the initial width. This applies only to 3–16 groups with at most 128 groups × slots. Partial timing data keeps the default order. No millisecond forecast is reported for a first run without estimates.

Simulation uses the actual admission queue, runs no commands and never changes the resource limits. It applies to 3–2,048 groups with up to 16,384 groups × slots. Pairwise checks stop at 128 groups. Live limits still apply before every launch and results stay in declaration order. Changing contention or a mix of unexpected durations can still make an order slower.

### Running numerical tests

A matrix or dataframe library may create its own worker pool. A one-thread test can then occupy several CPUs while other checks run. Agent OS sets per-process hints for [OpenBLAS](https://www.openmathlib.org/OpenBLAS/docs/runtime_variables/), [BLIS](https://github.com/flame/blis/blob/master/docs/Multithreading.md), [oneMKL](https://www.intel.com/content/www/us/en/docs/onemkl/developer-guide-linux/2026-2/improving-performance-with-threading.html), [NumExpr](https://numexpr.readthedocs.io/en/latest/user_guide.html) and [Polars](https://docs.pola.rs/api/python/stable/reference/api/polars.thread_pool_size.html).

The scheduler keeps smaller positive thread settings. The numerical hints respect the OpenMP thread allocation, except for Polars which has an independent pool. NumExpr also observes the configured maximum or its default of 64. These are startup settings. Libraries can use a different backend, configure their own pools or ignore them.

On x86-64 and ARM64 Linux, commands receiving one through four thread slots get `OPENBLAS_THREAD_TIMEOUT=20` unless the environment already sets it. A multithreaded library can spend much of a small quota spinning between calls. In the [OpenBLAS pthread implementation](https://github.com/OpenMathLib/OpenBLAS/blob/v0.3.31/driver/others/blas_server.c), this number is an exponent for a counter limit. The upstream default there is 28. The duration depends on the processor and library build. Single-threaded operations and other backends may be unaffected.

Compare repeated runs with the same thread count. For a build that normally uses 28, try `OPENBLAS_THREAD_TIMEOUT=28 aos ci run --fresh` alongside `aos ci run --fresh` with that variable unset. Compare elapsed time, total CPU and time inside each test. Short idle waits can save CPU during mixed workloads, while tight sequences of small operations can pay more to wake threads up.

If concurrency is part of the test, declare a separate step with the required `threads` and check the actual library pool from the test. Each independent suite group receives **one** thread, even when the suite can run several at once. A smaller pool can save CPU time and still make a particular test slower on an otherwise idle machine.

### Spread independent groups across CPUs

Try `"spread_cpus": true` **inside the suite** for single-threaded groups. On Linux, Agent OS can ask the kernel to [restrict a child to one allowed logical CPU](https://man7.org/linux/man-pages/man2/sched_setaffinity.2.html) before the program runs. This works with native runners and arbitrary commands. Descendants inherit that restriction, so a tool can see fewer processors. Keep the default for internally parallel groups, tools that adjust their own CPU masks and tests of machine topology.

Suites that opt in share a pool within one pipeline. Each group gets a different available CPU while it runs, including across successive commands. Extra groups start with their usual mask. A single allowed CPU, an unsupported platform, a missing mask or a denied request leaves ordinary placement in effect. The worker, discovery command, fixture creation and other steps keep their original masks. This does not grant exclusive use of hardware or change CPU, concurrency or memory limits.

`suite.cpu_hints` counts groups assigned a preference, even if a command fails to start or the kernel rejects it. A smaller mask can reduce migration or leave a group waiting behind other work. Compare repeated runs with the same storage, group count and CPU allocation. Use `scripts/benchmark-suite ./target/release/aos --spread --trials 12` to include a second scratch run with CPU placement enabled.

### Commands with heavy output

All runners and custom commands use the same log reader. Each stream starts with 512 bytes and grows to 8 KiB when the initial buffer fills. For long logs it keeps the first and last 4 KiB plus a truncation marker. The live view has its own rolling window. Discovery and binary stdout checks read their inputs in full, with separate limits.

On Linux the reader can check the running command's [write counters](https://man7.org/linux/man-pages/man5/proc_pid_io.5.html) after 512 KiB and, if needed, 2 MiB. A large write can still be in progress at the first check. At least 128 KiB of completed writes averaging 16 KiB or more enable a 64 KiB ring behind the 4 KiB prefix. The worker also asks for up to 256 KiB of [pipe capacity](https://man7.org/linux/man-pages/man2/F_GETPIPE_SZ.2const.html) without shrinking a larger pipe. The counters cover all descriptors and can include completed children. They decide whether to enter the bulk path.

Small lines and bulk output can have the same backlog. Growing every busy pipe can slow a producer writing small blocks. Missing counters keep the compact reader, and a denied resize leaves the kernel limit in force. Both streams drain through EOF even when the final log is clipped.

When a bulk log has at least 36 KiB [already queued](https://man7.org/linux/man-pages/man7/pipe.7.html), Linux can [move the interior directly](https://man7.org/linux/man-pages/man2/splice.2.html) to a verified [null device](https://man7.org/linux/man-pages/man4/null.4.html). The worker leaves at least 4 KiB in the pipe, reads an entire replacement window before updating the display and rechecks the backlog after at most 8 KiB of ordinary reads. A short transfer leaves more data for the reader. A missing operation falls back to ordinary reads. Discovery stdout and all fixture comparisons bypass this path.

## Share an input without sharing writes

An integration suite can build one deterministic file per invocation. Give the fixture command a size bound and let it write the file named by `AOS_FIXTURE`. By default each group gets a different writable file at its own `AOS_FIXTURE` path. For example, these arguments assume the project includes a migration command and two test programs.

```json
{
  "version": 1,
  "steps": [{
    "id": "ledger",
    "memory_mib": 384,
    "suite": {
      "case_memory_mib": 96,
      "fixture": {"argv": ["./scripts/seed-ledger"], "max_mib": 24},
      "cases": [
        {"id": "payments", "argv": ["./build/test-payments"]},
        {"id": "refunds", "argv": ["python3", "-m", "unittest", "test_refunds"], "report": "unittest"}
      ]
    }
  }]
}
```

The producer must exit with every writer closed, including background writers. The worker checks the size and change timestamps again before accepting results. The producer must close the database and leave a single regular, nonempty file within `max_mib` (1–256 MiB). A symbolic link, hard link, sidecar or failed producer stops the suite. Checkpoint database journals first. Agent OS opens the file read-only, removes its name and creates an independent inode for each writable copy. Where supported, the filesystem shares unchanged blocks until a write. On a filesystem without reflinks, the worker can locate [sparse regions](https://man7.org/linux/man-pages/man2/lseek.2.html) in a large seed once. It copies data ranges into new files and preserves the logical size and zero-filled holes. For repeated RAM copies of files at least 2 MiB long, an eight-page sample can justify a one-time scan for allocated zero-filled pages. Optimized builds combine every byte of a full page with a bitwise OR. Any nonzero bit keeps the page. A partial page must also be entirely zero to be skipped. With no usable layout the worker copies the whole file. Memory and space reservations always cover the logical size. A new run always creates a new seed, including `--fresh`. The default workspace is under private CI storage outside the checkout. Work directories are removed on normal completion, with stale leased work eligible for later cleanup.

To opt into RAM, set `"scratch_mib": 96` on the step and `"scratch": true` inside `fixture`. Reserve room for the original, every concurrent copy and temporary files including journals. At 24 MiB per file the example can hold three copies plus the seed. Reserve additional space if the cases write other files. The scheduler falls back to private disk storage before setup when RAM is unavailable. Actual output can exceed estimates and cause the command to fail. Avoid RAM for durability tests and databases that must survive a crash.

`suite.fixture` records `setup_us`, `setup_ms`, `bytes`, `copies`, `reflinks`, `hole_bytes`, `scratch` and the sum of copy times in microseconds. `hole_bytes` is the sum of logical bytes the copy routine could leave unwritten across all copies. Reflinks are counted separately. The setup interval is separate from discovery and execution. Each private copy counts toward its group's execution time. This feature assumes trusted code, deterministic input and independent consumers. Keep producer tests separate when creation itself is under test.

### Use a file already in the project

For a reviewed reference, set `"fixture": {"path": "tests/data/expected.txt", "max_mib": 2}`. Pick exactly one of `path` and `argv`. A path is relative to the **step** directory, even when individual commands change directory. Planning checks the name without reading the data. Execution opens a [visible project path](../src/project/files.rs) without following links and requires a single-link, nonempty regular file within the size bound. Keep it unchanged. The worker rechecks the input and its name before accepting a run. A project file remains visible to trusted project code through its ordinary path.

Only copies use temporary space for this source. With `scratch: true`, the minimum is one `max_mib` for the step. An existing reference plus one private slot can serve multiple writers in turn. Concurrent writers require room for more copies. For a suite made up entirely of output checks, omit `fixture.scratch`. Those checks need neither a generated file nor a private copy.

### Let readers share one file

When **every** group only reads the input, set `read_only` on the fixture. The producer still writes `AOS_FIXTURE`. Consumers open the path normally in any language.

```json
"fixture": {
  "argv": ["./scripts/build-catalog"],
  "max_mib": 64,
  "read_only": true
}
```

With two or more readers on Linux, the worker makes one new file with mode `0400`, sets up [inotify watches](https://man7.org/linux/man-pages/man7/inotify.7.html) on the file and its directory and releases the original. Every group can then read the same bytes. This also works with `scratch: true`. Reserve at least twice `max_mib` for setup, plus any space the tests need. Once the source is gone, extra readers need no additional copies. Memory, thread, process and command limits still apply.

Choose private writable copies for database journals, lock files or any test that might modify the input or its directory. A detected write, permission change, file replacement, sidecar or loss of monitoring during a shared run fails the suite, blocks dependents and prevents a successful result even if the file was restored. The check assumes trusted programs running as the same user. It cannot isolate malicious code or detect every filesystem operation. Do not rely on it for remote filesystems, memory-mapped writes or background processes that outlive the test.

Sharing is optional. A single group, a host without Linux watches or a failed watch setup gets private `0400` files. No tests run twice. In a result, `suite.fixture.read_only` means all consumers requested read access. `suite.fixture.shared` tells you if readers actually used one file. Setup time includes the initial copy for sharing. Both `copies` and `sum_copy_us` include that copy even if it had to be discarded before dispatch. Compare total wall and CPU time including setup. Small files and files that mostly contain holes may see little benefit.

A parser can read a shared file and still change a private buffer. The [in-memory examples](test-inputs.md) show how to isolate each test and avoid copying a large input for a small edit.

### Combine readers and writers

Use `fixture_access` on individual groups when only some of them write. For example, two checks can read a generated catalog while a third tests a migration on its own writable copy. A fourth can run without opening the catalog.

```json
{
  "id": "catalog",
  "memory_mib": 512,
  "scratch_mib": 144,
  "suite": {
    "case_memory_mib": 80,
    "fixture": {"argv": ["./seed"], "max_mib": 64, "scratch": true},
    "cases": [
      {"id": "prices", "argv": ["./prices"], "fixture_access": "read_only"},
      {"id": "tax", "argv": ["node", "tax.mjs"], "fixture_access": "read_only"},
      {"id": "migrate", "argv": ["python3", "migrate.py"], "fixture_access": "private"},
      {"id": "cli", "argv": ["./cli", "--help"], "fixture_access": "none"}
    ]
  }
}
```

| Group setting | What the command receives |
| --- | --- |
| Omitted | Inherits the fixture policy. The default is a private writable copy. |
| `private` | An independent writable file in a new directory. A read-only suite rejects this setting. |
| `read_only` | A monitored shared file on supported hosts with two or more readers. Otherwise a private file with mode `0400`. |
| `expect_stdout` | A binary comparison between the command’s stdout and the reference. No file path is passed. |
| `expect_lines` or `expect_nul` | All LF or NUL terminated records, in any order, with duplicate counts. No file path is passed. |
| `expect_json` | [One UTF-8 JSON document](json-assertions.md) with exact values, number spelling and array order. No file path is passed. |
| `none` | No file and no `AOS_FIXTURE` environment variable. The group still runs. |

A setting requires a suite fixture. Nulls and unknown values fail validation. Agent OS checks the whole list before running the producer, including groups from discovery. The configured producer always runs once, even if discovery returns only groups with `none`. For static lists, `aos ci plan` and the `ci_plan` tool report reader, writer and output check counts without running setup. Execution reports these counts for every fixture.

In the example, 144 MiB covers two 64 MiB files and 16 MiB for other temporary data. On Linux the worker holds a read-only descriptor to the monitored file while making each writer's private copy. It checks the watches before and after the copy and again at the end. A second writer must wait for the copy slot. Readers and unrelated groups can keep running within the other limits. When sharing is unavailable, each reader also needs a copy slot.

## Check properties of a binary stream

When the contract describes a format, a suite can check the length and selected byte properties of a program's output as it runs. The following complete manifest expects two three-byte identifiers terminated by newlines. It checks the overall length, alphabet, line count and positions of both newlines. Other identifiers with the same structure can pass. Use [an exact reference](#check-binary-output-directly) when the values themselves matter.

```json
{
  "version": 1,
  "steps": [{
    "id": "export",
    "suite": {
      "case_memory_mib": 16,
      "cases": [{
        "id": "identifiers",
        "argv": ["printf", "A12\nB03\n"],
        "expect_bytes": {
          "length": 8,
          "ops": "first-out=10+48..57+65..90,count=10,first-in=10,last-in=10",
          "equals": [0, 2, 4, 8]
        }
      }]
    }
  }]
}
```

- `length` is an exact byte count from 0 to 16 MiB. Short and long output fail. Empty output can pass only when the expected length is zero.
- `ops` accepts the same [1–32 operations](native-bytes.md#several-checks-on-one-buffer) as `aos ci reduce`. Supply one unsigned integer per operation in `equals`. The worker checks every byte within the declared length and drains excess output without retaining the payload. It collects short writes into blocks of at most 64 KiB. Checks can span blocks, including the final partial block.
- Use one `argv` without a reporter or another stdout comparison. A fixture can still supply an input file. Static and discovered cases follow the same rules. The planner reports `byte_operations` for a static list.
- A mismatch fails the case and blocks dependent steps. Only stderr enters the log. Inspect `stdout_check.actual_bytes`, `expected_bytes` and `first_difference` for a length mismatch. For an equal-length result, `stdout_check.byte_checks.first_failure` identifies the first wrong operation, starting at 1. A nonzero process exit retains its own diagnosis.

## Check binary output directly

Use `expect_stdout` for programs that emit one deterministic document, image, report or binary. Keep a separate, reviewed reference. This complete `.aos/ci.json` compares two implementations to the same committed file.

```json
{
  "version": 1,
  "steps": [{
    "id": "export",
    "memory_mib": 384,
    "scratch_mib": 40,
    "suite": {
      "case_memory_mib": 128,
      "fixture": {
        "argv": ["sh", "-ec", "cp tests/orders.bin \"$AOS_FIXTURE\""],
        "max_mib": 32,
        "scratch": true
      },
      "cases": [
        {"id": "reference-port", "argv": ["python3", "export.py"], "fixture_access": "expect_stdout"},
        {"id": "cli", "argv": ["./orders", "export"], "fixture_access": "expect_stdout"}
      ]
    }
  }]
}
```

The worker compares raw bytes from the command with the reference as the program runs. There is no output file, shell comparison or per-command input copy. The command gets no `AOS_FIXTURE`. Write diagnostics to stderr. Stdout can contain NULs and invalid UTF-8. A trailing newline matters. Do not mix this setting with a reporter, a native runner, nondeterministic content or programs that change behavior when stdout is a pipe.

- An exact match **and** successful exit are required. The worker drains remaining output after a mismatch. A failed command keeps its own error. A timeout or incomplete comparison cannot pass.
- Each completed comparison records `stdout_check` with `expected_bytes`, `actual_bytes` and `first_difference`. The latter is null on equality. Positions start at 1, including the first missing or extra byte. The live view displays the position when the first failure is an output mismatch. Neither the output nor the expected bytes enter the log. Stderr follows the usual log limits.
- For a generated fixture with `scratch: true`, reserve at least one `max_mib` for a suite with no file consumers. Any reader or writer raises the minimum to two. Add space for temporary files. Budget up to 512 KiB of comparison buffers per active output plus the pipe and the program. For Linux references above 64 KiB the worker can request a [larger pipe](https://man7.org/linux/man-pages/man2/F_GETPIPE_SZ.2const.html), up to 512 KiB. A denied request leaves the original pipe in place.
- For Linux references of at least 64 KiB it first tries an [immediate positional read](https://man7.org/linux/man-pages/man2/preadv2.2.html) per block. Any partial read, error or unsupported filesystem switches the stream to blocking reads on a separate thread, starting at the same offset. A match always requires the complete reference. Each reader gives the scheduler a chance to process stderr, other groups and deadlines during continuous output.
- `suite.fixture.stdout_checks` counts configured output groups. `suite.stdout_checks` counts completed comparisons including mismatches. Neither counts as a framework-reported unit test. Determine pass or failure from the actual group and suite results.

## Check a collection without sorting it

Suppose a catalog export promises the same product IDs, including repeated purchases, in **any order**. Reading two lists, sorting them and comparing corresponding items spends CPU on an order the contract never required. With `expect_lines` the worker indexes the reference once per suite. Every exporter can emit IDs as it finds them. There is no sorted output file.

```json
{
  "version": 1,
  "steps": [{
    "id": "purchases",
    "threads": "auto",
    "memory_mib": 192,
    "suite": {
      "case_memory_mib": 64,
      "fixture": {"path": "tests/data/purchases.txt", "max_mib": 4},
      "cases": [
        {"id": "python", "argv": ["python3", "purchases.py"], "fixture_access": "expect_lines"},
        {"id": "node", "argv": ["node", "purchases.mjs"], "fixture_access": "expect_lines"}
      ]
    }
  }]
}
```

- Pick **one delimiter per suite**. `expect_lines` splits on LF. `expect_nul` splits on NUL, convenient for paths containing newlines. Both inputs must terminate every record. Empty records count, CR is data, and no decoding, normalization or whitespace removal takes place. Keep `expect_stdout` for a promised order. Escaped formats with embedded separators need an unambiguous representation first.
- Each check takes one `argv` without a reporter. Only stderr enters the log. It must exit successfully and match the exact number of copies of every record. The [hash function](https://docs.rs/foldhash/0.2.0/foldhash/) selects a bucket. The worker always checks the bytes. It refuses to build an excessively crowded index. The reference can contain at most 1,048,576 records of up to 65,536 bytes each, excluding delimiters.
- An already grouped reference can save memory and work on large inventories with duplicates. The worker samples the beginning and, if it sees repeats, counts adjacent copies before allocating the index. It can compare entire runs against the original bytes while charging only the remaining copies. A reference with scattered duplicates still works. Keep the producer's natural order and benchmark before adding any sorting step. [Moving a few records or a block](record-assertions.md#when-only-a-few-records-move) can cost much less than a full shuffle. The worker chooses between buffered and streaming checks within the same reservation.
- Allow `max_mib + 24` MiB once for the reference and index, plus 5 MiB per concurrent group for private counts and buffers. Add these to `scratch_mib` and the ordinary group memory. In the example two groups fit in 166 MiB before other work. Static plans show `record_check`. Dynamic plans enforce the same budget after discovery and before generating the fixture.
- Read `suite.fixture.record_index` for total and distinct counts. Each `stdout_check.records` reports the separator, expected count and matched prefix count. On failure, `first_difference` locates the start of the first unexpected, excess or incomplete record in the actual stream, starting at byte 1. If complete records are missing at EOF, it points just past the last byte received.
- Measure total CPU and wall time with the same commands and budget. A tiny list, a single already ordered output or a producer with an efficient in-process comparison can cost less without an index. Never remove a sorting assertion from a test of sorting.

If the program already has many collections in memory, [keep a prepared record index in the test](record-assertions.md) or send a batch to `aos ci assert-records COUNT MAX_MIB [--nul]`. Avoid spawning a process per collection.

## Call the comparison from a test

The Linux x86-64 and ARM64 runner bundles include the same byte matcher as a relocatable object and a shared library. This can help when a debug build spends time inside byte-by-byte assertions. Benchmark your existing library first. A tuned equality check can already be faster if you only need a yes or no.

```sh
aos ci sdk
cc -I"$(aos ci sdk --include)" check.c "$(aos ci sdk --object)" -o check
```

```c
#include <aos_bytes.h>
#include <stdio.h>

int main(void) {
    const unsigned char expected[] = {1, 0, 3};
    const unsigned char actual[] = {1, 0, 3};
    size_t pos = aos_compare_bytes_v1(expected, sizeof expected, actual, sizeof actual);
    if (pos == SIZE_MAX) return 2;
    if (pos) fprintf(stderr, "Difference at byte %zu\n", pos);
    return pos != 0;
}
```

For dynamic linking use the full path from `aos ci sdk --library`. Read the JSON form once to pin all three paths to the same installed release. The command fails if the SDK is missing. A standalone development binary and the Mac client do not ship the Linux library. If caching a compiled test externally, include the linked object's digest in its build key.

The [C header](../os/runtime/ci/aos_bytes.h) specifies the stable ABI. Pass byte lengths and valid, initialized, contiguous buffers. Keep each buffer alive and unchanged for the whole call. A null pointer with positive length or a length above `PTRDIFF_MAX` returns `SIZE_MAX`. Callers must validate the buffer addresses. The first difference is one-based, with zero for equal contents. Comparisons can stop early. Use them only for public test data.

## Reproduce the comparisons

For individual results, see the [one-CPU test breakdown](benchmarks/0.8.0.md#individual-tests-on-one-cpu), [in-test times](benchmarks/0.8.0-cases.csv) and [the same checks running together](benchmarks/0.8.0-parallel.csv). Use the same storage on both sides when evaluating a compiler or algorithm change. Compare total wall and CPU time, including setup, for [reader and writer workloads](benchmarks/0.8.0.md#where-sharing-helps).

From this repository with its normal development tools, pass a built CLI path or omit it to use `aos` on PATH.

```sh
scripts/benchmark-suite ./target/release/aos --trials 8
scripts/benchmark-files ./target/release/aos --files 1024 --trials 12
scripts/benchmark-tests ./target/release/aos --workload fixture --rows 50000 --groups 8 --trials 8
scripts/benchmark-tests ./target/release/aos --commits 256 --trials 20
scripts/compare-execution ./target/release/aos --workload readers --with-workspace --trials 12
scripts/compare-execution ./target/release/aos --workload mixed --with-workspace --trials 12
scripts/compare-execution ./target/release/aos --previous /path/to/previous/aos --workload records --with-workspace --trials 8
scripts/compare-execution ./target/release/aos --previous /path/to/previous/aos --workload go --trials 8
scripts/compare-execution ./target/release/aos --previous /path/to/previous/aos --workload go-timers --trials 12
scripts/compare-execution ./target/release/aos --previous /path/to/previous/aos --workload go-split --trials 8
scripts/compare-execution ./target/debug/aos --previous /path/to/previous/debug/aos --workload inputs --trials 15
```

The [file benchmark](../scripts/benchmark-files) needs Linux, the Agent OS language SDKs and private temporary storage. It compiles the examples once. Each of the 17 programs signals readiness, generates its own files and verifies every read. A second check after timing validates all the outputs. The driver requires one worker and rejects fallback to disk during the RAM runs. Use `--disk /path` to choose another temporary directory for the baseline. Read `body_ns` and `cpu_ns` for the individual loops and `execution_ms` for the whole suite. Exclude trial −1. See the [per-language results](benchmarks/0.7.2.md#file-work-in-17-programs).

The project comparison discovers once outside the timed interval. It rotates sequential binaries with parallel Rust tests, a fixed pool of single-threaded groups, adaptive scheduling and adaptive scheduling with scratch. It checks every name, count and successful outcome against the first run, recording child CPU time and wall time. `--slots N` fixes the direct baseline size. `--previous PATH` includes an earlier suite-capable build. The ledger comparison uses one command slot, includes setup and verifies reopened balances, constraints, rollback, integrity and the same per-group report digests across storage strategies. Neither harness overwrites your manifest.

For a control with the same storage, use an executable private tmpfs or a host that allows execution in `/dev/shm`. On that Linux host run `TMPDIR=/dev/shm scripts/benchmark-suite ./target/release/aos --slots 2 --trials 12`. This puts the direct commands, fixed pool, adaptive run and comparison logs on RAM-backed storage for the entire comparison. Check that the scratch variant also reports `tmpfs`. Keep the same slot count for all direct baselines.

The `compare-execution` commands compare two builds under the same kernel limits. Omit `--previous` to capture one build. Wall and child CPU times include the CLI. Tool compilation happens once before timing. Use one CPU worth of quota for the record and mixed Go experiments and two for the split suite. For `go-timers`, set the same 250 or 500 millicore quota on both variants. An affinity mask alone does not impose a fractional quota.

- `records` needs a C17 compiler and an executable tmpfs with 136 MiB of free space and enough memory headroom for the scratch reservation. Each trial builds a fresh 64 MiB direct-addressed table. Eight consumers run one at a time, read every occupied record, sample unused addresses, transfer funds and verify all balances after reopening. The variants use sparse storage, written zero padding and nonzero padding. `--fresh` ignores timing hints. `--with-workspace` adds the current binary on the filesystem under `TMPDIR` so you can measure the effect of reflinks. Check `reflinks` in each sample. `allocated_per_copy` counts blocks reported by the filesystem and may include shared blocks.
- `readers` uses the same three layouts and resource limits as `records`. The eight readers verify every balance without making transfers. A fourth case hashes all 64 MiB eight times with OpenSSL and checks each digest against a stream constructed independently in Python. `current` gives each group a private file. `shared` requests one read-only file. `--with-workspace` repeats the same comparisons on the filesystem under `TMPDIR`. The driver rejects missing consumers, inaccurate results, unexpected storage and unexpected copy counts.
- `mixed` uses the same eight programs and three layouts. Groups 2 and 7 make transfers. The other six read the table. The private control makes eight copies. The shared run makes one file for the readers and one private file for each writer. All eight groups verify reopened balances. The driver requires three copies and the expected access counts when sharing.
- `go` builds standard-library test executables offline using the local Go SDK including its sources. The package and timer test names in [go_mix.py](../scripts/qa/go_mix.py) were verified with Go 1.26. Each version first performs a complete learning run (trial −1). Each subsequent run invokes seven complete packages plus 13 selected timer tests with at most two concurrent commands. Every test runs with one Go processor. The driver requires identical passing test and subtest names and rejects skips and failures.
- `go-timers` isolates the same 13 timer groups, with up to four concurrent processes. It includes a test that uses substantial CPU. Check the first run separately, then compare the paired trials. `groups` maps each group name to elapsed and child CPU microseconds. A missing CPU measurement is `null`.
- `go-split` uses the same seven complete packages with `--fresh` and no extra timer cases. Six packages form a suite and `text/template` runs as an independent step. Check `concurrent`, `initial_threads` and `peak` to distinguish a recovered slot from starting with a larger allocation. Inspect `other_ms` for the duration of the competing step.
- `inputs` measures a Git fingerprint in a new repository. Each round changes one of 32 files, computes the expected SHA-256 independently in Python and rejects missing or different results. Both programs read all 16 MiB. Trial −1 warms both executables and is excluded from reported medians. Match the build profile when comparing executables. The [0.7.1 measurements](benchmarks/0.7.1.md) compare development builds, which are also used by Rust integration tests.

[Back to CI](ci.md) · [Measured results](performance.md)
