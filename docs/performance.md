# How fast is Agent OS compared with ordinary Linux commands?

Agent OS runs on Ubuntu 24.04 LTS. The useful comparison is how quickly a specific job finishes on the same machine. Agent OS can schedule independent work, shorten a dependency chain's idle time, share file reads and move a build into review time. It cannot change a provider's response time or the CPU's peak throughput.

## Agent OS 0.9.31 for changed exports

When a late value changed, 1,920 prepared JSON comparisons on x86-64 took **351 ms instead of 878 ms**. Mixed Node and pytest commands spent 13.4% less time in assertions but took 3.6% longer overall. [The full comparison](benchmarks/0.9.31.md) covers both Linux architectures, successful cases and exact error locations.

## Agent OS 0.9.30 for serialized JSON

Across 43,792 prepared JSON assertions in 12 languages on the Linux VPS, **check time fell 56.2%** and whole-command time fell 13.5% compared with 0.9.29. The largest gains came from densely formatted exports. Mixed Node and pytest commands spent 14.4% less time inside the assertion but took 3.6% longer overall. The [paired measurements](benchmarks/0.9.30.md) separate matching, changed outputs, controls and startup.

## Agent OS 0.9.29 for shared searches and test scheduling

A batch of eight project queries took **18.1 ms** at the median on the two-CPU VPS, down from 95.9 ms. Across 90 paired CI jobs in Python, Ruby, PHP, JavaScript and TypeScript, whole jobs took **10.4% less wall time** than 0.9.28. The median individual group took 0.4% longer. The [paired measurements](benchmarks/0.9.29.md) cover overlap, single-search controls and resource limits down to 0.75 CPU and 220 MiB.

## Agent OS 0.9.28 for constrained suites and byte checks

With two slots and a 160 MiB suite budget, 48 fresh runs took **17.0% less wall time on Linux** and **19.3% less on the Mac** than 0.9.27. Total CPU time rose 1.8% and 1.2% respectively. A nine-language workload with one private copy slot took 9.7% less time. The first Linux controls took 3.4% longer. Separate JavaScript and TypeScript packet tests with native byte checks enabled took **45.2% less time across complete processes**. See [the controls, individual checks and scheduling bounds](benchmarks/0.9.28.md).

## Agent OS 0.9.27 for command previews and test execution

On the same two-CPU VPS, the median time to compare 16 command plans fell from **6.06 to 1.38 ms**. In 20 paired Node processes with native byte checks enabled, total elapsed time fell **50.6%** and CPU time fell **47.8%**. Across 100 separate CI suite pairs covering nine languages and controls, total elapsed time fell **5.9%** while individual child durations were nearly unchanged. See [the methods, resource limits and slower cases](benchmarks/0.9.27.md) for what each comparison measured.

## Agent OS 0.9.26 for navigation and unordered outputs

On a two-CPU VPS, revisiting eight files in one session took **0.147 ms per excerpt** at the median, down from 2.614 ms. Mapping a 98,304-directory Git inventory fell from **112.8 to 56.4 ms**. A mix of 16 different agent requests took 2.6% longer. Eight languages spent **15.7% less time inside unordered record checks** than in 0.9.25. Whole client processes saved 7.6% and separate command suites saved 3.0%. The [paired measurements](benchmarks/0.9.26.md) include slower inputs and the cost of checking tool updates before disconnecting clients.

## Agent OS 0.9.25 for agents and test output

On a two-CPU VPS with 3,072 generated TypeScript files, one batch of six impact queries fell from **200 to 26 ms** at the median. A forced file map refresh took 0.47 ms longer. In a separate single-CPU comparison with 0.9.24, eight clients spent **54.3% less time checking unordered records** and **31.7% less time across complete processes**. Full shuffles saved only 3.0% inside checks. See [the paired results and slower cases](benchmarks/0.9.25.md) before applying these results to another workload.

## Agent OS 0.9.24 for JSON and Node

Across seven JSON layouts and 14 direct clients, total assertion time fell **28.5%** and whole process time fell **8.0%** compared with 0.9.23. The [JSON and Node measurements](benchmarks/0.9.24.md) also compare ordinary Node byte operations with the optional native adapter on the same release.

## Agent OS 0.9.23 on a memory-limited runner

With two CPUs and 768 MiB, 16 CPython modules followed by four Chromium checks took **10.56 seconds** with separate phase budgets and **17.88 seconds** with a uniform reservation. On four CPUs the same settings saved 38.8% of elapsed time and used 43.7% more CPU time. Individual Python tests generally took longer as more ran together. The [18 paired measurements](benchmarks/0.9.23.md) include controls with equal worker counts.

## Agent OS 0.9.21 inside individual tests

On ARM64, 72 JavaScript byte tests took **193 ms** with the optional native adapter and **388 ms** with ordinary operations. In TypeScript the same checks took **227 ms** and **439 ms**. In each language, 55 test bodies took at most half as long at the median. Four short searches more than doubled. On a separate server with half a CPU, overlapping Python tests cut elapsed time **44.9%** while the sum of case times increased slightly. The [31 matched comparisons](benchmarks/0.9.21.md) show time to finish, CPU cost and individual durations separately. To check a project's own tests, [verify the same inventory with JUnit](junit.md).

## Agent OS 0.9.20 under CPU quotas

With three quarters of one CPU, CPython’s waiting tests took **12.65 seconds** with a learned pair of workers, down from **24.52 seconds** with ordinary Python on the same machine. CPU time grew 5.5%. On a shared Node producer, the job finished 15.6% earlier while the sum of individual test medians grew 59.2%. See the [28 Python, Go, Node and Rust comparisons](benchmarks/0.9.20.md) and [how to check the limiting resource](worker-pools.md).

## Agent OS 0.9.19 worker counts

On one CPU, CPython’s waiting tests took **10.19 seconds** with a worker count learned from earlier runs, down from **23.98 seconds** with ordinary Python. On two CPUs the same tests took **7.68 seconds**, down from **11.98 seconds**. The CPU-heavy set stayed at two workers and took 4–9% longer. The [paired Python, Rust and Node measurements](benchmarks/0.9.19.md) separate elapsed time, CPU cost and time inside each test. See [how to enable learning](test-execution.md#let-a-runner-learn-from-a-successful-run) for independent tests.

## Agent OS 0.9.18 test execution

On two CPUs, a 1,192-test TypeScript suite took **16.67 seconds** with two isolated Vitest threads and a private Node compile cache, down from **18.78 seconds** with four processes. The combined time inside tests fell from 11.55 to 6.25 seconds. Limiting the process pool alone also reduced time inside tests, but the job finished later. Compare both clocks before adopting a setting. The [paired measurements](benchmarks/0.9.18.md) cover one and two CPUs, NumPy’s linear algebra tests, independent numerical workers and short native byte checks. See [how to compare the same work](test-execution.md#compare-the-same-work) on your own machine.

## Agent OS 0.9.17 mixed byte checks

A job with 126 JavaScript, TypeScript and Python tests ran eight passes inside each test. On two CPUs it took **395 ms with the SDK**, 397 ms with the previous SDK, 3.79 seconds with automatic Node acceleration and 23.66 seconds with ordinary code. Against the previous SDK, 103 of 126 test medians improved and five at least halved. A separate 14-language trial found its strongest gains on generated rows. Ordinary loops often won on tiny inputs. See [the test timings, client calls and output comparisons](benchmarks/0.9.17.md).

## Agent OS 0.9.16 small inputs and repeated checks

On two CPUs, a job with 84 JavaScript, TypeScript and Python tests took **352 ms** with eight checks per test. It took 4,553 ms with ordinary code and 354 ms with the previous accelerated release. Across four conditions, 203 of 336 test medians at least halved against ordinary code. Against 0.9.15, 13 at least halved and three at least doubled. On a fresh 272-byte input, one native count took 5.2 µs versus 20.5 µs before. Including library loading it took 81.6 µs versus 89.0 µs. See [test timings, client calls and output comparisons](benchmarks/0.9.16.md).

## Agent OS 0.9.15 time inside tests

On two CPUs, a job with 84 JavaScript, TypeScript and Python tests took **345 ms**, down from 4,471 ms, with eight byte checks per test. With one check it took 315 ms, down from 880 ms. The Node tests used the optional preload. Python used explicit SDK calls. Across four conditions, 235 of 336 test medians at least halved and 32 at least doubled, mostly on tiny inputs. See [the timings, optimized alternatives and 17-language output checks](benchmarks/0.9.15.md).

## Agent OS 0.9.14 CI under resource limits

On the two-vCPU VPS, a mixed job with 629 passes and five skips took **1.84 seconds** at the median, down from 2.23. At 1½ CPUs, every paired job finished sooner but the median CPU cost rose 19%. Across 381 individually timed tests, only 53 had a lower median at that cap. Separately, a small job blocked on process slots finished **38 ms** after the slots became available, down from 372 ms. See [CPU limits, queue recovery and per-test measurements](benchmarks/0.9.14.md).

## Agent OS 0.9.13 JSON comparisons

A 72-test JavaScript, TypeScript and Python job compared reordered JSON exports on the two-vCPU VPS. With eight comparisons per test, it took **613 ms** with the new checker, 921 ms with the previous library and 4,192 ms with ordinary parsing. With one comparison the same job took 351, 392 and 1,060 ms respectively. All 336 combinations of client and layout had a faster median call than before. Preparing the reference could take longer, and identical bytes showed little change. See [measurements for 12 languages](benchmarks/0.9.13.md) and [when to reuse a reference](json-assertions.md).

## Agent OS 0.9.12 checks during waits

A job with 629 passes and five skips finished in **2.43 seconds on two CPUs and 4.44 seconds on one**, down from 3.87 and 7.64 seconds. The scheduler used measured waits to admit independent work. CPU-intensive controls showed no consistent improvement and simultaneous wake-ups could make tests slower. See [the timings, manual tuning and limits](benchmarks/0.9.12.md).

## Agent OS 0.9.11 independent steps and streams

With two vCPUs, a Go timer and Python CSV job took **1,016 ms** after the scheduler started returning unused suite slots. The original graph took 1,263 ms. Overlapping work often increased CPU time and the time inside individual tests. The warm project build finished first in 12 of 20 pairs. For large frames sent to `aos ci reduce` in whole writes, the median time per batch fell from 12.58 to 7.48 ms. See [the results, costs and controls](benchmarks/0.9.11.md).

## Agent OS 0.9.10 repeated checks

When a test needs several byte calculations on the same input, [group them in one call](native-bytes.md#several-checks-on-one-buffer). A 144-test JavaScript, TypeScript and Python job with 96 alternating calls per test took **1,260 ms on one CPU and 851 ms on two**. With the earlier native adapter it took 2,237 and 1,384 ms respectively. The batch saved CPU in all 24 pairs. With just one input per test, there was little difference in total time. See [measurements by test and language](benchmarks/0.9.10.md).

## Agent OS 0.9.9 scheduling and search

A suite with 1,943 passes and 17 skips took **2.91 seconds** with per-group memory estimates compared with 4.29 seconds using separately tuned steps. A 90-test JavaScript and TypeScript job on one CPU took 476 ms with the opt-in byte search adapter, 589 ms with indexed loops and 1,483 ms with ordinary callbacks. Small inputs and early matches often favored the original code. See [scheduling and search results](benchmarks/0.9.9.md).

## Agent OS 0.9.8 update verification

The installer read and verified 14 pinned tool trees in **15.94 seconds** at the median, down from 22.46 seconds on the same VPS. [Verification, restart scope and downtime](benchmarks/0.9.8.md) are measured separately.

## Agent OS 0.9.7 calculations inside tests

On one CPU, a 58-test JavaScript and TypeScript job took **1,459 ms with ordinary typed array reductions, 528 ms with indexed loops and 397 ms with the opt-in adapter**. The first and last configurations ran the same expressions. All three detected the same wrong answer. Each includes startup, input reads and assertions.

Ten more languages called the same implementation. On two large inputs, 128 of 240 complete processes and 2,714 of 3,360 timed operations took at most half the baseline time. Small buffers and already optimized loops sometimes favored the existing code. See [the full measurements](benchmarks/0.9.7.md) and [when to enable the adapter](native-bytes.md).

## Agent OS 0.9.6 record checks and CPU time

For a job that checks 64 reordered file inventories in eight languages, reusing a record index cut median elapsed time on one CPU from **2,981 to 745 ms**. Total CPU fell from 2,967 to 729 ms. The baseline counted occurrences, including duplicates. Across 4,608 large reordered checks inside programs, 4,369 took at most half the time of the faster native method. For 16 files, starting a program and loading the library usually cost more than the checks saved.

See the [individual checks, JSON comparisons and complete project](benchmarks/0.9.6.md) and [how to choose a comparison](record-assertions.md).

## Agent OS 0.9.5 checks inside test programs

When the test already has serialized JSON, [compare it against a prepared reference](json-assertions.md). Across 103 different package records in eight languages, the median paired speedup was **7.48× per check**. Including setup and exit, the eight sequential programs went from 678 to 333 ms in total and used about half the CPU time. The median paired speedup for complete programs was 1.96×.

For the larger graph, median time per assertion went from 15.80 to 1.69 ms. Direct byte equality still won on already identical data. This requires opting into the assertion and preserving the test’s intended rules. [See the full measurements](benchmarks/0.9.5.md) for all 48 trials, one-command jobs and a separate whole-project comparison.

## Agent OS 0.9.4 output checks and result delivery

On one CPU, the same 17 programs each wrote 16 MiB. From release of the loaded programs until verified exit, median aggregate elapsed time fell from **853 to 756 ms** and CPU time from 852 to 753 ms. In a separate workload, six filename exports with repeated values fell from 58 to 42 ms. Nine installed tools were about even on one CPU and slower on two.

For the private live console, the delay from the end of the checks to the client result fell from 775 to 22 ms on the same host. The compression tests took about the same time. See [the full measurements](benchmarks/0.9.4.md) for the individual checks, complete project and cases that slowed down.

## Agent OS 0.9.3 execution under CPU and memory limits

For one order-independent inventory assertion in 17 implementations, **post-start time dropped from 2.24 to 1.62 seconds on one CPU**. The program still had to produce every filename with every duplicate. Adding reference setup back took 1.70 seconds. At a quarter of a CPU, eight programs checking two exports each took 6.28 seconds sorting and 4.23 seconds streaming.

With two CPUs and 848 MiB, the 17 jobs with two exports each took 6.65 seconds on 0.9.2, 3.90 seconds with the revised automatic planner and 3.30 seconds after adopting the streamed assertion. Giving both runners enough memory to run both commands removed the scheduling advantage. A single small project inventory checked faster in-process.

See the [time inside each check, whole jobs and project runs](benchmarks/0.9.3.md) and [when to keep ordered matching](test-execution.md#check-a-collection-without-sorting-it).

## Agent OS 0.9.2 test execution and CPU placement

On the same two vCPUs, **214 tests took 3.76 s sequentially, 2.97 s in a fixed pool and 2.15 s with adaptive scheduling and private RAM**. The adaptive run used about 10% less CPU time than the sequential run. Changing just the runner from 0.9.1 had mixed results. The fastest configuration with optional [CPU placement](test-execution.md#spread-independent-groups-across-cpus) took 2.02 s in the separate all-RAM comparison.

For backlogged large logs, time in the actual write loop fell 22% and whole-job CPU dropped 19% across 432 pairs. Seven ordinary programs together were flat. The [full results](benchmarks/0.9.2.md) include [test-body timing](benchmarks/0.9.2-placement.csv), [Go](benchmarks/0.9.2-go.csv) and [CPython](benchmarks/0.9.2-python.csv).

## Agent OS 0.9.1 execution, output and Git

On two vCPUs the same **210 checks took 4.33 s as sequential binaries, 3.24 s in a fixed pool and 2.24 s with adaptive scheduling and private RAM**. The private RAM run used 17% less CPU than the sequential run. Changing only the runner from 0.9.0 to 0.9.1 made a small difference in either direction.

On one vCPU a checked byte assertion ran about 15× faster and its integration test about 2× faster. For sustained large writes, the time inside the producing program fell 37.5% in aggregate. The seven-command mix was flat. The [full comparison](benchmarks/0.9.1.md) includes the [individual tests](benchmarks/0.9.1-cases.csv), [ordinary commands](benchmarks/0.9.1-commands.csv), [Git checks](benchmarks/0.9.1-git.csv) and [input strategies](test-inputs.md).

## Agent OS 0.9.0 execution and CPU limits

On the same two vCPUs, 208 tests finished in **4.16 s as sequential binaries, 3.19 s in a fixed pool, 2.74 s with adaptive scheduling and 2.28 s with adaptive scheduling plus private RAM**. The project already used the latter configuration on 0.8.1 and the two releases were close. With temporary storage held on RAM, adaptive scheduling cut the fixed pool’s 2.30 s to 2.06 s.

We also timed every test body individually. In the combined comparison of two optimized dependencies and disposable RAM storage, 36 of 208 bodies consistently halved elapsed time on one CPU. Ten consistently halved CPU time. In the Go timer suite at half a CPU, 0.9.0 cut the median from 4.30 s to 1.39 s by overlapping real waits after learning. The 615-check mix was much closer at 5.87 s and 5.65 s.

The [execution measurements](benchmarks/0.9.0.md) separate whole-job gains from time inside tests. They cover direct output checks across 17 languages, SQLite transactions, the optional native byte matcher, scheduling under pressure and cases where an optimization slowed individual checks. Download [per-test body timings](benchmarks/0.9.0-cases.csv), [concurrent timings](benchmarks/0.9.0-parallel.csv) or [workload comparisons](benchmarks/0.9.0-workloads.csv).

## Agent OS 0.8.1 project search

Seven queries against this repository took **3.54 ms instead of 10.27 ms** on one VPS core. Server CPU time fell from 9.66 ms to 3.09 ms. All 48 pairs finished in less than half the time. A search for absent names in 880 files split the wins evenly. The [51 workloads](benchmarks/0.8.1.md) include clustered and dense matches, duplicate calls, full result paging and a busy Mac.

## Agent OS 0.8.0 execution time

The same 178 tests on two vCPUs took **4.19 s directly, 2.99 s in a fixed pool and 2.09 s in the project configuration**. The project configuration used 21.7% less CPU time than direct execution. It won all 16 pairs and halved time in six. With all strategies on RAM, the fixed pool took 2.29 s and the project configuration took 2.06 s. On disk alone, adaptive scheduling was 5.3% slower than the fixed pool.

On a single vCPU, eight serial lookups against a freshly generated 64 MiB table took **392 ms with private copies and 83 ms with one monitored input**. Eight full SHA-256 checks took 841 and 601 ms respectively. For writers, a [vectorized scan](benchmarks/0.8.0.md#fewer-cpu-instructions-per-page) of zero-padded data beat 0.7.3 in 48 of 48 pairs. Sparse writes took about 1 ms more.

Seventeen programs verifying every record in a fresh 64 MiB export ran in 2.92 s instead of 3.62 s on one CPU. They spent 19.3% less CPU time, including setup and cleanup. The [per-language table](benchmarks/0.8.0-languages.csv) separates each group’s time from shared costs.

See the [workloads and controls](benchmarks/0.8.0.md), [individual times](benchmarks/0.8.0-cases.csv) and [tests running together](benchmarks/0.8.0-parallel.csv). Project timings exclude compilation. Reader and writer timings include data generation, copies and cleanup.

## Agent OS 0.7.3 execution and project search

All 174 checks took **3.83 s directly and 2.10 s using adaptive groups and private RAM scratch** on two vCPUs. The second setup used 14.6% less CPU time. When every strategy used RAM, the fixed pool took 2.10 s and the adaptive setup took 2.07 s. In a separate experiment that changed only adaptive overlap within Agent OS, it saved a median of 44 ms across 32 pairs and used 1.5% more CPU time.

A delayed file close during a replacement could cause a second scan of an entire checkout. On 10,000 files on Btrfs, the median lookup immediately after that sequence fell from 19–20 ms to 0.41–0.46 ms. An ordinary guarded edit including its read and lookup still took about 28 ms. The [matched workloads and measurements](benchmarks/0.7.3.md) include all 16 rounds per execution strategy and 36 pairs per file event pattern.

## Agent OS 0.7.2 execution and feedback

On two vCPUs, all 173 tests took **3.75 s directly, 2.89 s in a fixed pool and 1.79 s with adaptive grouping and RAM scratch**. The last strategy used 25.2% less CPU time than direct execution. Compilation was outside the timed interval. With RAM scratch, 0.7.2 beat 0.7.1 in eight of twelve rounds. With disk-backed temporary data, 0.7.1 won eight of twelve. Adaptive scheduling alone split the wins evenly with the fixed pool on disk.

Separate one-core measurements found that 30 of 173 individual tests took at most half the time when changing the build and temporary storage. Only one Rust test halved its time with storage held equal. The [full results](benchmarks/0.7.2.md) include [per-test timings](benchmarks/0.7.1-cases.csv), CPU trade-offs, checks for regressions and a busy Mac where fixed concurrency won.

On a busy CPU, 140 of 160 hashing loops finished in half the time or less with 0.7.2. The median time for the whole batch dropped by only 2.5%. On a quiet CPU, the hashing time barely changed. In a separate [file test](benchmarks/0.7.2.md#file-work-in-17-programs), switching disposable files from disk to RAM cut both elapsed and CPU time by at least half for 12 of 17 programs in two independent runs. Tests that check persistence still need real storage.

The worker now starts queued work sooner after process slots become available. In eight trials the median delay fell from 7.07 s to 0.28 s. The live console returned an ordinary 4 KiB log in 0.31 ms against 1.72 ms previously over a local socket. These are separate from the test execution figures.

## Agent OS 0.7.1 test execution

On this two-vCPU VPS, **173 project tests took 1.75 s** through Agent OS with private RAM storage. Direct execution took **3.65 s**, and two fixed workers took **2.72 s**. Median CPU time fell by 18.5% against direct execution. Giving all runners RAM storage narrowed the difference to **2.03 s** with a fixed pool and **1.90 s** with private scratch. Compilation is outside these intervals. Every strategy ran the same named checks.

A long suite can now reclaim a CPU when a shorter check exits. Across eight pairs of 598 Go tests and subtests, median elapsed time went from **5.61 s on 0.7.0 to 4.01 s on 0.7.1**. The project suite alone was nearly tied across releases. Under a single CPU quota, the 173 project tests took 5.36 s directly and 4.11 s with private scratch. On the Mac, raising concurrency from six to ten groups saved 182 ms and cost 1.24 extra CPU seconds.

See the [individual tests, CPU estimates and controls](benchmarks/0.7.1.md), [raw observations](benchmarks/0.7.1.json) and [reproduction commands](test-execution.md#reproduce-the-comparisons).

## Agent OS 0.7.0 test execution

On the same two-vCPU VPS, **171 tests took 1.96 seconds** with adaptive scheduling and private temporary files in RAM. Direct execution took **3.93 seconds** and a fixed two-worker pool took **2.93 seconds**. Across twelve rounds, the RAM-backed configuration finished ahead of both alternatives every time. The median time saving within each pair against direct execution was 48%. The new configuration used 19% less CPU time, measured separately. Both configurations ran all named tests. Compilation time is excluded.

| Same Linux tests and inputs | Median wall time | Median CPU time |
| --- | ---: | ---: |
| One binary at a time with two Rust test threads | 3.93 s | 4.16 s |
| Two independent groups on disk | 2.93 s | 4.02 s |
| Adaptive groups on disk | 2.81 s | 3.77 s |
| Adaptive groups with disposable RAM storage | 1.96 s | 3.36 s |

Giving every runner RAM storage in a separate twelve-round comparison brought direct execution to **2.79 seconds** and the fixed pool to **2.11 seconds**. Adaptive scheduling with private scratch took **1.91 seconds**, 9.9% less time than the fixed pool by the ratio of medians. It beat the fixed pool in ten of twelve rounds. Temporary storage accounts for a large part of the improvement above.

With perfect overlap of that last row's CPU work, two vCPUs could do it in about 1.68 seconds. That is a workload estimate. An indivisible computation, disk operation or timer can still determine when a test finishes. The effect on an individual test depends on what that test does.

See [the measurements and limitations](benchmarks/0.7.0.md), [raw observations](benchmarks/0.7.0.json) and [reproduction steps](test-execution.md#reproduce-the-comparisons) for the one-CPU and Mac comparisons, an individual Rust search test, mixed Go workloads and storage-heavy integration tests.

## Agent OS 0.6.0 CI

On a two-vCPU AMD EPYC VPS, four equal SHA-256 jobs took **302 ms** through CI and **300 ms** with two direct workers. CI used an average of **1.905 CPU cores** out of two available. That is CPU time divided by wall time, about 95% of the quota on this workload. It does not measure the percentage of peak processor instructions, memory bandwidth or disk throughput. The direct workers had lower p95 latency.

Each row below gives the median and 95th percentile of 24 measured trials in milliseconds. One warm-up is excluded. Cases rotate within each round. The [raw observations](benchmarks/0.6.0.json) include individual CI timings, the measured binary digests and limits. [Run the same benchmark](ci.md#measure-your-own-machine) with `--slots 2 --trials 24 --mib 160`. Repeat the CPU case with `--workload cpu` under a 150% CPU quota. Each run had 1 GiB of RAM, no swap, 144 tasks and a private cache on Btrfs.

| Workload | Method | Median | p95 | Mean cores |
| --- | --- | ---: | ---: | ---: |
| Even, 2 CPUs | Direct serial | 595.04 | 730.27 | 0.992 |
| Even, 2 CPUs | Direct parallel | 299.83 | 328.05 | 1.930 |
| Even, 2 CPUs | `aos run` | 305.67 | 399.93 | 1.897 |
| Even, 2 CPUs | `aos ci run` | 301.82 | 395.41 | 1.905 |
| Even, 1.5 CPUs | Direct serial | 561.65 | 858.06 | 0.991 |
| Even, 1.5 CPUs | Direct parallel | 409.65 | 605.34 | 1.475 |
| Even, 1.5 CPUs | `aos run` | 567.82 | 834.79 | 0.997 |
| Even, 1.5 CPUs | `aos ci run` | 425.12 | 601.29 | 1.472 |
| Uneven, 2 CPUs | Manifest order | 410.45 | 428.31 | 1.369 |
| Uneven, 2 CPUs | Learned order | 299.45 | 362.46 | 1.837 |
| Make + header check | Direct parallel | 374.62 | 451.87 | 1.837 |
| Make + header check | CI, unknown check cost | 796.82 | 956.94 | 0.993 |
| Make + header check | CI, explicit estimates | 392.18 | 470.62 | 1.817 |

**Where scheduling helps.** Each even case hashes four 160 MiB streams. The uneven case hashes 160, 160 and 320 MiB, with the largest job last in the manifest. Learning to launch it first reduced median elapsed time by 27%. The 1.5-CPU case shows what happens when two runnable jobs share a fractional allowance. The ordinary command runner reserves whole cores for unannotated commands. CI can use the fraction when there is headroom. Every case verifies all digests.

**Where estimates help.** A Make fixture compiles and executes eight independent programs alongside a short header check. Without an estimate or history, an early check can leave the compiler stuck with one thread for the entire build. Specifying a 750 ms compile and a 5 ms check gave Make two threads on all 24 trials. The scheduler ran the cheap check afterwards. The direct comparison runs `make -j2` and the same check. Both variants of this scheduling experiment disable learned history.

### Prepare a build while an edit is under review

The fixture changes a C header on every trial. Preparation compiles the proposed bytes in a separate directory. After the edit lands, the job verifies the artifact and executes it against the new expected output. All 24 hits restored a distinct inode using a Btrfs reflink.

| Work performed | Median ms | p95 ms |
| --- | ---: | ---: |
| Make rebuild and execute | 114.27 | 147.41 |
| CI fresh build and execute | 116.58 | 176.15 |
| Prepare the proposed change | 111.16 | 167.78 |
| Verify the prepared artifact and execute | 8.56 | 13.00 |
| Preparation plus verification and execution, paired by trial | 118.51 | 178.92 |
| Make with an unchanged source and existing target | 4.56 | 5.89 |

The 8.56 ms result is the **remaining wait** when preparation completes during review. Doing both parts sequentially cost slightly more than a fresh build. Applying the patch is outside all build timings. An unchanged Make target was cheaper still. Use preparation when overlap is likely and avoid speculative builds during contention.

### Agent responsiveness under load

With the private worker running two CPU-intensive commands, an existing MCP connection looked up 120 filenames in a 10,000-file Git project. Median lookup latency was 0.26 ms and p95 was 1.15 ms. Initial mapping took 17.3 ms before the job started. This short [coexistence test](../scripts/check-coexistence) measures the workspace index, excluding SSH, browser and model time. A busy VM can have different tail latency from run to run.

## Changes since 0.4.3

On 100,000 files, four related search requests took **322 ms** in one batch, down from **1,112 ms**. Reading eight known files took **61 ms**, down from **177 ms**. The newer release won all 30 pairs in both cases. One four-name trace already shared a pass in 0.4.3. It improved less and occasionally regressed.

Each duration gives median / p95 in milliseconds. Speedup divides the earlier median by the new median. Wins count paired trials where 0.5.0 finished first.

| Files | Operation | 0.4.3 | 0.5.0 | Speedup | Wins |
| ---: | --- | ---: | ---: | ---: | ---: |
| 10,000 | Fresh project map | 20.87 / 27.57 | 18.73 / 23.30 | 1.11× | 22/30 |
| 10,000 | Eight known excerpts | 22.66 / 29.97 | 14.27 / 19.61 | 1.59× | 30/30 |
| 10,000 | One four-name trace | 68.65 / 96.19 | 65.56 / 74.17 | 1.05× | 23/30 |
| 10,000 | Four search requests | 207.05 / 267.70 | 58.03 / 95.96 | 3.57× | 30/30 |
| 100,000 | Fresh project map | 206.46 / 251.87 | 163.53 / 205.00 | 1.26× | 30/30 |
| 100,000 | Eight known excerpts | 176.83 / 195.08 | 60.91 / 77.49 | 2.90× | 30/30 |
| 100,000 | One four-name trace | 503.36 / 741.81 | 465.47 / 603.30 | 1.08× | 23/30 |
| 100,000 | Four search requests | 1112.42 / 1504.86 | 321.64 / 474.41 | 3.46× | 30/30 |

The [comparison harness](../scripts/compare-builds) rotates which release goes first on the same Btrfs tree, excludes a warmup per case and checks answers before accepting any timing. There were no failed comparisons. The [480 individual timings](benchmarks/0.5.0.json) include binary digests, trial order and sample standard deviations. Host contention can affect both versions. The foreground service allowed two CPUs, 768 MiB, 128 tasks and no swap.

- **Fresh commands** include CLI startup. A map reads a generated Git index and counts all visible files. One `aos batch` reads eight exact paths spread across the tree. Each returned digest must match the source file. In 0.5.0 Git checks those names together without building a complete map.
- **Open connections** use an MCP process per release. The trace and the batch each locate four names in the last file. The batch includes two text searches, a symbol search and a reference search. The benchmark follows every continuation, requires full coverage and checks locations and hashes. Compatible searches share reads in 0.5.0. The first map is outside these timings. An inventory that expires during measurement has to be rebuilt.

To repeat, use the signed Linux binaries from [v0.4.3](https://github.com/Clensh/Agent-Operating-System/releases/tag/v0.4.3) and [v0.5.0](https://github.com/Clensh/Agent-Operating-System/releases/tag/v0.5.0). Point `OLD` and `NEW` at each verified `bin/aos`. Run in this repository as an unprivileged user with space for a disposable tree.

```sh
export TMPDIR="$HOME/.cache"
mkdir -p "$TMPDIR"
python3 -IB scripts/compare-builds --samples --trials 30 --paths 10000 "$OLD" "$NEW"
python3 -IB scripts/compare-builds --samples --trials 30 --paths 100000 "$OLD" "$NEW"
```

See the [workload checks](measurements.md#agent-tools-and-workload-limits-in-050) for real CPU, memory and process ceilings.

## Agent OS 0.5.0 and ordinary Linux tools

### From the first lookup to the twentieth

We started each method from scratch, looked up 20 distinct filenames in sequence and verified every returned path. Each cell gives a cumulative median in milliseconds across 30 trials. The speedup compares one MCP session to a separate Git process for each name. The last column identifies the first lookup where the cumulative MCP median was lower.

| Files | Git ×1 | MCP ×1 | Git ×20 | Cached list ×20 | MCP ×20 | Speedup at 20 | First win |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Agent OS (288) | 2.14 | 6.01 | 35.90 | 2.25 | 8.55 | 4.20× | 4 |
| 10,000 | 5.64 | 21.45 | 93.58 | 12.12 | 24.60 | 3.80× | 5 |
| 100,000 | 29.65 | 180.22 | 558.30 | 137.48 | 188.80 | 2.96× | 7 |

The small tree was a fresh Git import of [these Agent OS sources](https://github.com/Clensh/Agent-Operating-System/tree/d0d7991976bb692638fb14d2c6235420ba8fd108). The other two used generated projects. The [comparison script](../scripts/compare-linux) accepts `--source /path/to/clean/checkout` to repeat the real-source session test. For generated projects use the [reproduction commands](#reproduce) below.

A single Git command won the first lookup everywhere. The in-memory dictionary built from `git ls-files -z` won the full static sequence on all three trees. It does not update during a session. The MCP session includes protocol setup, tool discovery, path filtering and Linux file watches. The sequence has no edits or pauses. Expiry and path changes can force a rebuild, so a long gap between questions can erase the benefit.

### Individual operations

The direct commands are Git, one ripgrep invocation for four identifiers and `cc -O2 -c`. Fresh starts a CLI process. Connected uses an existing MCP process after one map. Each cell gives median / p95 milliseconds over 30 trials after warmup. Each alternative must return the expected result.

| Files | Operation | Direct | Fresh | Connected |
| ---: | --- | ---: | ---: | ---: |
| 10,000 | File count | 7.19 / 9.99 | 21.02 / 25.33 | 0.301 / 0.440 |
| 10,000 | One basename | 5.70 / 6.90 | 20.70 / 25.03 | 0.367 / 0.462 |
| 10,000 | Clean status | 27.75 / 35.12 | 29.92 / 38.11 | 27.38 / 35.52 |
| 10,000 | Four identifiers | 47.02 / 78.74 | 51.41 / 94.03 | 34.17 / 67.14 |
| 10,000 | C compilation | 57.59 / 98.04 | 82.75 / 99.64 | — |
| 100,000 | File count | 40.50 / 57.57 | 144.42 / 204.92 | 0.272 / 0.487 |
| 100,000 | One basename | 26.36 / 28.67 | 132.25 / 156.93 | 0.720 / 1.04 |
| 100,000 | Clean status | 186.92 / 235.86 | 189.08 / 248.88 | 173.89 / 224.41 |
| 100,000 | Four identifiers | 351.51 / 558.62 | 587.11 / 810.11 | 331.38 / 572.50 |
| 100,000 | C compilation | 71.30 / 93.06 | 63.76 / 96.17 | — |

A warm file count reuses the map, while Git prints the tracked paths. Agent OS also admits visible untracked paths and filters private names. The sets can differ outside the fixture. The fresh CLI takes extra time to assemble this information. The connected trace also returns hashes, sample lines and test leads. Its 100,000-file median beat a single ripgrep command, while its p95 was higher. Git status used Git in every case. The same compiler ran on both sides. Compilation results varied in both directions, so there is no consistent evidence for faster builds.

### Idle resources

After mapping and searching 100,000 indexed names, both MCP processes remained connected without input for 32 seconds. The 0.4.3 process kept its watches and 12,144 KiB of anonymous resident memory. The 0.5.0 process released its watches and fell from 12,164 to 380 KiB of anonymous memory. Total resident memory on that process fell from 14,260 to 2,476 KiB. Both processes subsequently found and read a newly added file. This fixture materialized directories and the Git index only.

A separate 17-second check ran two private console instances without a viewer. The read system call counter rose by 1,094 in 0.4.3 and 272 in 0.5.0. Both returned 19 history points after reconnect. The newer console returned a current status sample. The counters describe one observation. They do not measure bytes transferred or CPU time. Reproduce with the [idle probe](../scripts/check-idle).

```sh
python3 -IB scripts/check-idle "$OLD" "$NEW"
python3 -IB scripts/check-idle --console "$OLD" "$NEW"
```

## Earlier measurements with 0.4.2

Agent OS 0.4.2 runs on Ubuntu 24.04 LTS. The practical speedup comes from reusing work between tool calls. On this VPS, **20 sequential filename lookups including startup were 4.4× faster on the Agent OS source tree, 3.9× on 10,000 files and 2.4× on 100,000 files** than running Git for each lookup. Git won the first lookup. For an unchanged checkout, a simple cached dictionary won over the full sequence.

### Time from a fresh start

Each series starts from scratch and looks up 20 distinct basenames in order. The table shows the cumulative median for the entire sequence in milliseconds over 30 series. Lower is faster. The last column gives the first lookup where the Agent OS median beat separate Git commands.

| Files | Git per lookup | Cached Git list | Agent OS session | Speedup vs separate commands | First win |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 248 | 39.63 | 2.43 | 8.93 | 4.4× | 4 |
| 10,000 | 94.62 | 12.73 | 24.52 | 3.9× | 5 |
| 100,000 | 503.16 | 125.33 | 205.52 | 2.4× | 8 |

- **Git per lookup** starts `git ls-files -- "*/NAME"` for each basename. The harness reads and checks each answer.
- **Cached Git list** runs `git ls-files -z` once and builds a Python dictionary of basenames to paths. It includes that setup cost. It assumes the checkout stays unchanged and has no invalidation or untracked file discovery.
- **Agent OS session** starts `aos mcp`, negotiates the protocol, reads the tool list and calls `find_files` for each basename. It builds a filtered inventory including untracked files and installs Linux watches where possible. Its search also supports partial names and ranking.

The small checkout was a fresh Git import of this repository’s 248 files at [v0.4.1](https://github.com/Clensh/Agent-Operating-System/tree/v0.4.1). Its queries sampled 20 unique Rust filenames spread through `src/`. The two larger workspaces used generated files. All requests were back to back with no edits or pauses. New paths, Git metadata changes and expiry can trigger a rebuild. A watched inventory expires after 30 seconds at most. Without complete watches the limit is 3 seconds. Spreading requests over long model turns can reduce or erase the benefit.

Host load affected first-look timings. In a separate 30-pair check on the same 100,000-file checkout, the 0.4.2 build returned the first name sooner in 15 pairs and later in 15. It completed all 20 requests sooner in 17 pairs. The median full-session times were 182 ms on 0.4.1 and 196 ms on 0.4.2. There was no consistent startup win.

### Earlier individual operations

Each cell gives the median / p95 in milliseconds. **Direct** starts the usual command. **Fresh** starts a separate `aos` process. **Connected** sends a request to an already running MCP server. The first map and one warmup of each command are excluded here. The C build uses the CLI runner only.

| Files | Operation | Direct | Fresh | Connected |
| ---: | --- | ---: | ---: | ---: |
| 10,000 | Read the file count | 9.12 / 11.35 | 25.59 / 32.83 | 0.386 / 0.528 |
| 10,000 | Find one exact basename | 6.51 / 9.11 | 24.07 / 29.24 | 0.458 / 0.746 |
| 10,000 | Report a clean Git tree | 84.81 / 110.67 | 79.45 / 111.65 | 79.60 / 98.28 |
| 10,000 | Locate four identifiers | 60.30 / 75.69 | 76.37 / 114.43 | 58.50 / 87.13 |
| 10,000 | Compile one C file | 78.85 / 90.19 | 81.78 / 95.34 | — |
| 100,000 | Read the file count | 41.33 / 56.83 | 152.33 / 204.81 | 0.280 / 0.395 |
| 100,000 | Find one exact basename | 28.89 / 42.42 | 187.49 / 222.18 | 0.753 / 1.10 |
| 100,000 | Report a clean Git tree | 178.11 / 252.72 | 182.18 / 269.09 | 182.79 / 261.88 |
| 100,000 | Locate four identifiers | 421.84 / 559.84 | 801.92 / 1051.65 | 490.54 / 747.73 |
| 100,000 | Compile one C file | 57.96 / 84.04 | 60.52 / 87.84 | — |

Connected filename lookups were about **14×** and **38×** faster respectively than a new Git process. A count is especially cheap because it reads the existing map while Git prints every tracked path. Git status was close in both directions. The small C compile took about 4% longer through the runner. A single ripgrep command took 422 ms to scan 100,000 files for four symbols versus 491 ms for an agent trace. Agent OS traces also report hashes and group locations by symbol.

The harness verifies matching answers on these clean fixtures. Git and the agent tools can return different sets of files on a real checkout. In particular, Agent OS filters private paths and may include untracked files.

### Guarded edits across releases

This comparison is between two Agent OS builds on the same host. Each cell gives median milliseconds for 0.4.1 → 0.4.2. The speedup compares whole cycles. A median total can differ from the sum of the individual medians.

| Files | Read | Apply edit | Next lookup | Whole cycle | Speedup |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 10,000 | 21.52 → 6.31 | 35.48 → 21.88 | 21.70 → 0.428 | 76.54 → 28.63 | 2.7× |
| 100,000 | 173.91 → 20.75 | 192.75 → 36.29 | 197.17 → 1.10 | 561.26 → 60.84 | 9.2× |

A trial runs `aos read` and `aos edit --apply` as fresh commands, then looks up the file on a connected session. After timing, it reopens the file through the session and compares the SHA-256 and exact lines with the expected edit. The script alternates which build runs first, discards one warmup and measures 30 cycles per build. Each starts with a warm path inventory. The file is tiny. Larger file writes and slower disks can dominate this operation.

Single-file reads, outlines and guarded edits now ask Git about the literal path. The Linux watcher keeps its path list across a complete guarded exchange when it can confirm the destination still exists as an ordinary file. Changes to ignore rules, unexpected events and ambiguous moves force a refresh. Each edit still checks the original digest, uses an atomic exchange and syncs data to disk.

## Reproduce

Run from the repository as a workspace user with space for a disposable tree. The scripts use the Python standard library. The second command creates 100,000 files and can take several minutes.

```sh
mkdir -p "$HOME/.cache"
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 10000 --trials 30 --sessions
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 100000 --trials 30 --sessions
TMPDIR="$HOME/.cache" python3 -IB scripts/benchmark --binary /usr/local/bin/aos --paths 100000 --guarded-edits 30
```

Include `--baseline /path/to/older/aos` on the last command to compare against an older build with guarded edits. Keep the two binaries available throughout the run.

Measured on 14 December 2026 on a shared two-vCPU x86-64 VPS with 3.7 GiB of RAM and a compressed Btrfs workspace. The release build ran with Git 2.43.0, ripgrep 14.1.0 and GCC 13.3.0. The harness rotates the order of the alternatives, verifies the answers, times local wall-clock latency and uses nearest-rank p95. The filesystem page cache stays warm. The session measurements include setup through receipt of each answer and exclude teardown.

The [fixture](../scripts/qa/bench.py) puts 1,000 tiny Rust files per package on disk and commits them locally. Four unique identifiers occur in the final file. The [comparison](../scripts/compare-linux) counts NUL-delimited paths, finds that last filename, checks a clean porcelain status and compares a single fixed-string whole-word ripgrep invocation with a four-symbol trace across all result pages. Both build variants compile the same 32-function C file to the null device with `cc -O2 -c`. [Session timing](../scripts/qa/navigation.py) samples distinct files spread across the tree. The [edit benchmark](../scripts/qa/edit_bench.py) changes one literal in the first file.

These measurements cover local tools on one Linux installation. They cannot establish a kernel speedup, whole-project build speed, code quality, remote desktop responsiveness or the time a hosted model takes to complete a task.
