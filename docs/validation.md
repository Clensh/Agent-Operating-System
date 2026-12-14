# Implementation and validation plan

[Plan](../README.md) · [Runtime](runtime.md) · [Interface](interface.md) · [Updates](updates.md)

## Order of work

| Phase | Deliverable | Exit condition |
| --- | --- | --- |
| 0 · Establish the baseline | Stock Debian host, pinned T3 and providers, repeatable project fixtures and workload recorder | Reproduce an agent turn, identify its processes, prove how to observe active work and block new launches. Run the native Git baseline below. |
| 1 · Remote workflow | Headless image, paired T3, private Host console, supervised workers and durable job records | Start a job, disconnect, restart the supervisor, reattach from another device and reconcile the existing job. |
| 2 · Agent workflow | Native Git adapter, GitHub integration, project index, shared test evidence and resource controls | Take a fixture issue through a tested PR in a dedicated test repository. Compare the result against ordinary Git and repeat with simultaneous edits. |
| 3 · Desktop | Local and remote Xfce profiles, desktop reconnect and session protection | Switch profiles without reinstalling. Run headless without a compositor or persistent display encoder. |
| 4 · Updates | Signed release feed, recoverable A/B images, migration checks and idle interlock | Pass every fault test below on a VM and on physical hardware before enabling stable automatic updates. |
| 5 · Release | Versioned cloud image, installer, recovery guide, source manifest and benchmarks | Restore a clean host from backup, pass extension compatibility tests and complete two consecutive unattended upgrades. |

## Git compatibility evidence

The planning exercise ran native Git 2.54.0 (Apple Git-157) against disposable local repositories. All four combinations of SHA-1 or SHA-256 object IDs and files or reftable reference storage passed the checks below. These observations describe Git itself on one machine. Agent OS, Linux images, network interruptions and GitHub server behavior remain untested.

1. Initialize an unborn branch named `trunk` and a local bare remote with matching formats. Commit a base file. Stage an edit, change it again and create ignored and untracked files, including a filename containing a tab and newline. Save porcelain v2 NUL-delimited status and both binary diffs.
2. Create two linked worktrees on separate branches from the same commit. Commit conflicting edits to the same line. Check that the other branch is visible, each index is separate and `git merge-tree --write-tree` reports a conflict. Compare the original checkout and file contents to the saved state.
3. Give both workers the same prior value for a private ref. Advance it from the first worker. Verify that `git update-ref` refuses the second stale update and retains the first.
4. Publish one branch to the local remote and independently read its exact tip with `git ls-remote`. Attempt a conflicting non-fast-forward push together with a new branch using `--atomic`. Check that neither remote change occurred and the original checkout is intact.

Before calling a platform supported, repeat with the shipping Git and T3 versions. Cover LFS, submodules, sparse and partial checkouts, shallow history, clean and smudge filters, signing requirements, hooks, file permissions, case collisions, Unicode paths, renamed repositories, custom remotes and repositories without a network connection. Record supported, degraded or unsupported for each capability. Run the [future backend](version-control.md) through the same applicable cases and verify export back to Git with standard clients.

## Measure the work a user experiences

Compare stock Debian plus T3 with Agent OS using identical machines, CPU quotas, kernel versions, project commits, provider versions and network conditions. Test both a fresh cache and a warm cache. Include a baseline with equivalent caching enabled to isolate scheduler gains. Use recorded, sanitized tool sequences for repeatability and separate live hosted runs for end-to-end experience.

Run a small project, a dependency-heavy monorepo and a browser test at 1, 4 and 8 simultaneous sessions. Alternate baseline and candidate runs. Collect at least 30 runs per primary case, report median and 95th percentile, sample count, variance, failures and raw traces. Record provider wait separately. Test the smallest host first. Measure idle resources after ten quiet minutes and include T3 in the host total.

### Proposed targets

These are engineering goals to validate. No speedup is claimed.

| User-visible outcome | Initial target |
| --- | --- |
| Warm workspace to first successful test | At least 25% lower median time than the equally warm baseline on the dependency-heavy fixture. Report cold starts separately. |
| Concurrent work | At least 20% more completed local jobs per hour than the equally cached baseline under contention, with no more than 5% single-job regression. |
| Storage | At least 30% less additional physical space for eight equivalent workspaces than eight independent dependency installs. Include retained snapshots and caches. |
| Remote response | On a 50 ms round-trip link, 95% of terminal echoes within 150 ms and status changes within 500 ms. Test separately at 150 ms round trip, 1% packet loss and 2 Mbit/s. |
| Control service | Under 64 MiB proportional memory and 0.5% of one CPU idle for the custom supervisor and Host backend combined. Report whole-system usage separately. |
| Reliability | Zero lost accepted jobs, duplicated non-idempotent actions, unauthorized activations or reboots during protected work in the fault suite. |

Track CPU seconds, peak memory, physical bytes written, cache hit rate, queue delay and cost per completed job. Reject a throughput win that drops tests, weakens isolation, changes result correctness or hides failed jobs.

## Code quality and release gates

- Require formatting, lint, type checks, unit and integration tests for supported components. Test the Rust core on supported architectures. Review unsafe code, concurrency, storage migrations and changes to permissions explicitly. Record build inputs and dependency versions.
- Use a fixed set of bug fixes, cross-package changes, refactors and conflicting edits. Compare agents with and without the OS tools using the same model, task budget and starting revision. Evaluate held-out tests, unintended edits, time to first correct patch, tool calls, tokens and operator interventions. Count failed tasks. Reject speed improvements that reduce correctness.
- Verify the project map against fresh scans on 100,000 tracked files. Record cold build time, warm first-page latency, update delay, memory and disk cost. An incomplete map must say so. No benchmark may reuse another workspace's private overlay.
- Test upgrades from the previous stable version, mixed adapter versions and a clean rollback. Keep a reproducible fixture for each production incident. Release blocking failures include data loss, permission expansion, false successful checks and repeat publication after a lost response.

## Fault tests before release

- **Busy host.** Saturate CPU, exhaust a worker's memory budget, fill a cache and simulate slow storage. The operator must remain able to inspect and stop the affected job. Protect source and database writes.
- **Unreliable connection.** Disconnect during a command, resume from a second device, expire a session and replay an old event cursor. Reconcile from host state. Do not duplicate the command.
- **Reboot race.** Submit work during the countdown and at the final lock. Exercise waiting approvals, scheduled starts, detached shells, unsaved desktop changes and lost T3 telemetry. Every accepted request must run once or receive a visible recovery state.
- **Bad release.** Reject modified, stale, expired, wrong-platform and mixed-version assets. Test loss of GitHub access, signing-key rotation, insufficient space and a full boot partition.
- **Failed activation.** Interrupt staging at each write boundary. Boot an image with a failed local health check. Recover the previous verified version and compare project and database contents. Repeat with an unavailable provider and verify that it cannot trigger a reboot loop.
- **Isolation.** Verify that a worker cannot read another project's credentials, administer the host, change release policy or write to another trust domain's cache. Confirm that revoking a device closes active control channels.
- **Job recovery.** Terminate the supervisor before and after each durable transition and after an external action but before its acknowledgement. Check job IDs, live worker ownership and remote state. Simulate read-only storage, a failed flush, a full journal and a damaged backup. Verify [recovery objectives](recovery.md#recovery-objectives).
- **GitHub.** In an isolated test organization, inject duplicate and reordered deliveries, expired credentials, a fork PR, changed review requirements, a superseded head and a merge queue run. Lose the response after creating a PR. Verify that the agent reconciles it without a second publication or a stale merge.
- **Extensions.** Kill the indexer, stall a harness, corrupt an optional cache and reject a protocol major. Confirm the [documented fallback](extensions.md), bounded restart attempts and continued operation of unrelated jobs.
