# Decide when to run more test workers

An independent test that waits on a pipe, timer or queue can leave a CPU idle. A second worker may be able to run another file during that wait. Test workers also consume memory and process slots, and they may wake up at the same time. Measure CPU cost and individual test latency alongside total time.

## Run a controlled comparison

Use an [argument or environment setting the runner understands](test-execution.md#size-a-runners-own-worker-pool). For example, this command uses the built-in Node test runner. Replace the paths with independent files. Confirm the native command accepts the flags and reports the expected tests before using the manifest.

```json
{
  "version": 1,
  "steps": [{
    "id": "protocol",
    "argv": ["node", "--test", "--test-concurrency=@workers", "--test-reporter=tap", "test/read.js", "test/write.js"],
    "memory_mib": 192,
    "worker_pool": {
      "max": 2, "worker_mib": 96, "worker_tasks": 24, "coordinator_tasks": 12, "adaptive": true
    },
    "report": "tap"
  }]
}
```

1. Set a safe `max` and measure memory and task use, including helper processes. The values above are examples. Include the parent in `memory_mib`. With two workers this example reserves 288 MiB and 60 tasks. On a two-CPU host, both may fit even on the first run.
2. Run `aos ci run --fresh` for the ordinary sizing control. Then run `aos ci run` to collect a complete observation. Both execute the tests. Fresh runs bypass history and leave it alone.
3. Inspect `aos ci plan`. Compare its `thread_plan` and `worker_limits` with the next full run's `worker_pool.workers` and `worker_pool.limited_by`. Inspect `worker_pool.learned_worker_millicores` for the actual policy in use.
4. Repeat in alternating order. Compare wall time, CPU time, the slowest tests, memory and failures. Check identities and skip statuses. Equal counts cannot detect substitutions. Pin [reporter totals](test-execution.md#require-an-exact-count) where possible.

Keep phases with different demands separate. A fast file and a file waiting on a database might have little in common. Use a single command for groups that must share state or run in a fixed order. Leave adaptive sizing off when concurrency itself is under test.

## Size sequential phases separately

One command may run a memory-intensive build and then a larger parallel test group. If it reads separate controls, declare a ceiling for each.

```json
{
  "max": 6, "worker_mib": 256, "worker_tasks": 24, "coordinator_tasks": 12,
  "env": [{"name": "BUILD_WORKERS", "max": 2}, {"name": "TEST_WORKERS", "max": 6}]
}
```

Place this object in `worker_pool`. Set `memory_mib` to cover the parent and the most expensive first worker. If four workers fit, the two phases receive two and four. The scheduler reserves four workers, 108 tasks and an additional 768 MiB. An inherited `BUILD_WORKERS=1` reduces only the first phase. Check `worker_pool.phase_workers` after the run. Keep `adaptive` off. If phases overlap, use separate budgeted steps.

### When phases need different resources

A browser might need many more threads than a unit worker. Charging that much for every unit worker can leave CPUs idle. If a single command **finishes one phase before starting the next**, give the lighter phase its own estimates. This example uses a command that reads both variables. It keeps one browser worker and allows up to four unit workers.

```sh
pool='{"max":4,"worker_mib":268,"worker_tasks":148,"coordinator_tasks":28,"env":[{"name":"UNIT_TEST_WORKERS","max":4,"worker_mib":96,"worker_tasks":16},{"name":"BROWSER_TEST_WORKERS","max":1}]}'
aos ci exec --plan --memory-mib 352 --worker-pool "$pool" -- ./run-tests
aos ci exec --memory-mib 352 --worker-pool "$pool" -- ./run-tests
```

The pool supplies the largest cost in **each** dimension. Each phase inherits both costs unless it specifies smaller positive integers. A task is a process or thread. A phase can set `worker_tasks` only when the pool has a task estimate. CPU cost remains common to the whole command. Start with measured high-water marks and include a margin. The numbers here describe a small test fixture.

The example pays 84 MiB of fixed costs plus the largest first worker. The coordinator uses 28 task slots. With four CPUs and at least 468 MiB and 176 task slots available for this command, the scheduler can fit four unit workers and one browser worker at different times.

| Reservation | Unit phase | Browser phase | Peak used for admission |
| --- | ---: | ---: | ---: |
| Memory including coordinator | 84 + 4 × 96 MiB | 84 + 268 MiB | 468 MiB |
| Tasks including coordinator | 28 + 4 × 16 | 28 + 148 | 176 |
| CPUs | 4 | 1 | 4 |

For the next CPU slot, at least one phase must have room for **both** its memory and its tasks. A phase with spare memory and a different phase with spare tasks cannot qualify together. Once the CPU slots are allocated, the scheduler can still add memory and tasks for heavier phases. It shares spare capacity across pending commands one worker at a time. Running commands retain their reservations until they finish.

- Inspect `phase_workers` in the planned or completed `worker_pool`. It lists the values supplied to the program. `workers` and `AOS_THREADS` give the peak count. When the counts differ, the live view shows the range. The preview names the phases.
- `memory_limited_phases` and `task_limited_phases` identify which part of the reservation would need to grow for one more worker, up to each phase's own maximum and the pool's current width. Both can apply. A command can reach its peak worker count while one phase is constrained.
- Check `memory_plan_mib` and `task_plan` in `aos ci plan`. Foreground plans and completed steps include `reserved_mib` and, if requested, `worker_pool.reserved_tasks`. The host can get busier before launch. A preview never holds capacity.
- A runner that ignores a variable receives no benefit. If a phase keeps browsers, services or threads alive across the boundary, count those in the fixed costs or use separate steps. These estimates guide scheduling. They do not enforce a limit on the child or change how the runner isolates tests.

## Why a worker count changes

The scheduler checks actual room again as steps complete. A stall during setup can limit the first command. Once a later sample is clear, another pool can use the available slots. It keeps both the original resource envelope and the current limits. A command that has already started keeps its worker count.

A cold build can leave the ten-second I/O average high even after the disk is idle. On Linux, a single pending worker pool can start up to four workers while this average is above 5% and at most 10%. The scheduler checks the cumulative [Linux pressure stall counters](https://docs.kernel.org/accounting/psi.html) in two existing samples. It uses the “some” counter so a partial wait still counts while another process runs.

- The samples must be at least 100 ms apart with no new I/O waits in the job’s cgroup. Memory pressure must stay at or below 2% at both readings.
- For a gap under 250 ms, the ten-second average must be flat or falling. The host and ancestors must show zero new I/O waits.
- With at least 250 ms of direct evidence, the average can rise within the same band. A host or ancestor may record at most 5 ms of waits over the entire interval, at most 2% of the shortest qualifying gap. The job still has to record zero.

Missing or reset counters, another active command or a changing set of counters prevent this recovery. The scheduler never delays a launch to obtain a sample and never carries this decision into the next launch. All normal CPU, memory, process and command reservations still apply. Look for `worker_pool.io_recovered` when the check allowed more than one worker.

The plan maps each constrained step to one reason in `worker_limits`. A completed step records its own `worker_pool.limited_by`. Both fields are optional. A command meeting its configured or learned maximum may have no entry. Several constraints can apply at once.

| Reason | What to check |
| --- | --- |
| `cpu` | CPU quota, process affinity and reservations already in use |
| `memory` | Available memory, other running steps and per-worker estimates |
| `tasks` | Available process and thread slots, coordinator and child counts |
| `parallelism` | Pipeline command limit, including concurrent steps |
| `io_pressure` or `memory_pressure` | Recent storage or memory stalls |
| `headroom` | Remaining process slots and the minimum memory allowance for each command |

Changing a reservation only changes the scheduler’s accounting. Underestimating memory, tasks or CPU can cause failures. Check actual process counts and cgroup events before raising concurrency.

## When Linux can learn a different size

Only a successful full run with `adaptive: true` and `worker_tasks` can teach a new size. Explicit `worker_millicores` selects a fixed reservation instead. Each qualifying command runs for at least one second and shows a voluntary wait. The scheduler charges the higher of child CPU time and whole-group usage, including sibling activity. Check `observed_wait`, `worker_pool.measured_cpu_us` and `worker_pool.spare_cpu` for that observation.

The scheduler takes the largest of the observed quota delays and runnable stalls. These can overlap. Linux exposes CPU charges and throttle counters in [cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html#cpu). The [CPU pressure counter](https://docs.kernel.org/accounting/psi.html) tracks time when at least one task was stalled. A quota can throttle several [per-CPU run queues](https://docs.kernel.org/scheduler/sched-bwc.html) during a burst.

### At least one CPU

- If the delay is at most 10% of elapsed time, subtract it. Up to 30% of one remaining CPU per worker qualifies for an initial reservation of 500 millicores each. The scheduler checks all other limits before trying a wider run.
- A further increase to as many as four workers per CPU requires at least 25% less elapsed time, at most 25% more total CPU time and at most 10% of one remaining CPU per worker. This earns a 250 millicore reservation.
- A wider run that saves less than 10% or costs over 50% more CPU drops back one level. A 250 millicore pool also drops back when its spare CPU margin disappears.
- A delay above 10% can preserve a proven width only when delay stays within 50% and runnable stalls within 20%. The scheduler deducts at least 10% of elapsed time and all runnable stalls. The same positive test count, a matching reservation, at least 25% time savings and at most 25% extra CPU are required. `worker_pool.retain_only` identifies the restricted observation. The next launch cannot exceed the observed number of workers.

### Less than one CPU

Between 500 and 999 millicores, a single worker can earn a two-worker trial. Each worker reserves half of the quota rounded down, never less than 250 millicores. The quota period must be known and the longest estimated pause must be at most 100 ms. Check `worker_pool.pair_millicores` for an eligible observation.

For the ordinary CPU check the scheduler subtracts the **entire** delay before comparing usage with the smaller CPU quota. Delay must stay within 50% of wall time and runnable stalls within 10%. One worker must use at most 30% of the remaining quota. Doubling that load projects to 60%. A measured pair can keep its width at up to 75% of the remaining quota, allowing for the same 25% CPU cost margin. The pair must also save at least 25% of elapsed time and spend no more than 25% extra CPU compared with the single worker. It cannot earn a third slot. A different half-quota invalidates the pair. Below 500 millicores the worker floor permits just one.

### When the runner reports test durations

If the usual CPU test fails, a [JUnit report](junit.md) with a duration for every pass gives the scheduler another way to assess a job with 500 to 999 millicores. To try two workers, the single worker must use at most 37.5% of the full quota. The longest pass may occupy at most half the command. Even excluding that pass, the remaining durations must add up to at least half the command. Reported time cannot exceed the available worker time by more than 12.5%. These checks limit trials on jobs dominated by one test, time spent outside tests or overlapping clocks.

Inspect `worker_pool.timed_pair` for this decision. The table shows the maximum percentages for either observation. CPU cost uses the quota over the full elapsed time. Delay and runnable stalls use elapsed time directly.

| Workers | CPU used | Delay | Runnable stalls |
| ---: | ---: | ---: | ---: |
| 1 | 37.5% | 25% | 20% |
| 2 | 75% | 50% | 30% |

The same two-worker ceiling, inventory, elapsed time savings, CPU cost comparison and per-test checks still apply. The limit on total delay allows for simultaneous throttling of several runnable threads. A worker count cannot change while the command is running.

### History and fallback

`worker_pool.retained_max` limits a proven width or a subcore pair. An unprofitable increase normally defers another trial for three qualifying observations. Missing measurements can reset the policy sooner. A different reported count starts a new comparison or drops an unverified pair.

For runners that can emit a single [JUnit XML report](junit.md), use `"report":"junit"` with an `@junit` output argument. A different case inventory clears the comparison even if the pass count stays the same. Pin the verified digest to require that inventory for the current run too.

If the runner records durations for every pass, a shorter batch can still cost too much inside the tests. The adaptive pool drops back one level when any of the following occurs at a wider setting, including a width held through moderate throttling.

- The sum of passing test durations grows by more than 25% and at least 250 ms.
- The slowest passing duration grows by more than 50% and at least 100 ms.
- With at least 100 passes, the 95th percentile grows by more than 50% and at least 25 ms.

A wider run can delay a group of tests even if its slowest case and total stay flat. None of these measures identifies a particular test. History keeps the sum, maximum and, for larger inventories, 95th percentile alongside the inventory digest and aggregate counters. Switching between complete and incomplete timings clears the comparison. Two reports without complete timings still use the ordinary elapsed time, CPU and inventory checks. A slower test never changes the runner’s pass status.

Hints are local to the checkout path and manifest. They contain no reusable test outcomes. Timing directories must be private, owned and writable by the current user, outside the checkout. A failed full run tries to clear the hints it used. Interruptions and storage errors can leave older hints on disk. Check a fresh control after moving a job or substantially changing its inputs.
