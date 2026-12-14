# Runtime and storage

[Plan](../README.md) · [Interface](interface.md) · [Updates](updates.md) · [Validation](validation.md)

## One host, two modes

Start with x86-64 on a UEFI machine or full virtual machine that boots its own kernel. Qualify ARM64 with the same tests once the T3 binary, providers and browser work there. A container-only VPS can run the application layer, but its provider controls the kernel and boot process. Advertise the reduced update capability during setup.

| Component | Responsibility | Lifetime |
| --- | --- | --- |
| Linux and systemd | Drivers, networking, accounting, resource limits, service supervision | Boot to shutdown |
| T3 Code | Projects, threads, provider CLIs, approvals, terminal, previews | Non-root user service with lingering, independent of login |
| Rust supervisor | Observe pressure, admit jobs, report health, coordinate maintenance | Event-driven service with a local Unix socket |
| Worker environment | Run a project's tools and tests within its assigned resources | One per trust domain, reusable while healthy |
| Desktop | Xfce, terminal, file manager, settings and browser | Local login or explicit remote session |
| Update installer | Verify and activate a specific signed release | Short-lived privileged helper |

Use the [T3 CLI](https://t3.codes/docs/cli) and supported integration points. Keep T3 as the only writer to its own database. Prove that provider and tool launches can enter the correct worker before promising per-thread controls. Where T3 cannot provide that hook, run a separate T3 environment per trust domain, meter the whole environment and explicitly mark individual job metrics unavailable. Never infer ownership from a process name.

## Make spare capacity useful

1. **Discover real limits.** At boot and after a VM resize, intersect online CPUs, affinity and ancestor CPU quotas. Take the smaller of physical memory and finite parent memory limits. Inspect available disk bytes, metadata space and device latency. Track VPS steal time, thermal throttling and battery state where available.
2. **Prioritize interactive work.** Put the host UI, remote access and supervisor in protected systemd slices. Give interactive work four times the relative CPU weight of batch work under contention. Leave cores available to builds when interactive work sleeps. Use [cgroup v2](https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html) memory protection and bounded worker memory, process and I/O limits. Verify controller support. Use measured concurrency limits if I/O weights are ineffective.
3. **Budget the whole process tree.** Start by leaving the greater of 1.5 GiB or 15% of effective RAM for host services, plus measured desktop use. Deduct running workers' budgets and a safety margin before launching another build. Estimate the next build from its recent 95th-percentile peak or a conservative project preset. Divide compiler and test parallelism across all active builds. A job that cannot fit gets an explanation and a smaller preset.
4. **Adapt under load.** Sample [Linux pressure stalls](https://docs.kernel.org/accounting/psi.html) every second during work. Initially reduce new build slots by one after 10 seconds of memory full stalls above 2% or I/O full stalls above 5%. Stop new heavy work under severe pressure. Restore one slot after 30 healthy seconds below half the thresholds. Cap by available memory and CPU. Age queued jobs to prevent starvation. Tune these starting values from traces.
5. **Do less when idle.** Subscribe to events, back off polling and coalesce file changes. Launch browsers, language servers and toolchains on demand. Reap only owned, disposable processes with no active clients. Trial bounded [zram](https://docs.kernel.org/admin-guide/blockdev/zram.html) on low-memory hosts and disable it if compression increases stalls.

### Example on the recommended VPS

On an 8-vCPU, 32 GiB host, reserve 4.8 GiB for core services. If the desktop uses 2 GiB and other workers have 3 GiB budgeted, 22.2 GiB remains before the safety margin. Two builds estimated at 9 GiB each fit with 4.2 GiB left. A third waits. Start each build with four compiler jobs, then lower parallelism if memory pressure rises. An agent waiting on Claude consumes no compiler slot.

## Storage by value

Keep two bounded, read-only OS slots separate from the writable data volume. Start with Btrfs on that volume. Compare against ext4 on actual VPS storage before choosing a default for each image.

| Data | Handling |
| --- | --- |
| Projects, credentials and T3 state | Separate private locations, encrypted backups and tested restores. Exclude from automatic eviction. Protect the live database from expensive recursive snapshots. |
| Source and worktrees | Share Git objects with linked worktrees within one trust domain. Use sparse checkout where the project permits. Use [reflinks](https://btrfs.readthedocs.io/en/latest/Reflink.html) for explicit template copies. A normal Git checkout does not automatically share file contents. |
| Packages and build output | Use [pnpm](https://pnpm.io/motivation), [uv](https://docs.astral.sh/uv/concepts/cache/) and compiler caches where compatible with project lockfiles. Scope writable caches by trust domain. Include toolchain, target, flags and input digests in build keys. Never share credentials or mutable build trees. |
| Text, logs and captures | Trial [Zstd level 1](https://btrfs.readthedocs.io/en/latest/Compression.html) for source and logs. Rotate logs by size and age. Skip redundant compression of video and archives. Keep disposable caches outside snapshots. |

At 80% data-volume use, evict cold, reproducible artifacts to 70%. At 90%, pause new disk-heavy jobs and show the largest consumers. Check physical allocation, snapshot references, free metadata and space for the pending update before writing. Retain active, dirty, untracked, ignored, unmerged and unpushed work. If ownership is uncertain, request review. Use [T3 cleanup](https://t3.codes/docs/project-settings) only where those guarantees hold. Never remove scratch projects solely because they are old.

Snapshots help undo mistakes. A separate encrypted backup protects against loss of the machine. Test both recovery paths.
