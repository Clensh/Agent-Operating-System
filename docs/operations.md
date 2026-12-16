# Run Agent OS

The native installer targets Ubuntu Server 24.04 LTS on x86-64 with systemd, unified cgroups, stock OpenSSH and an SSH host key you have verified. It installs workstation services on the host. A PC can use the same headless setup, including local SSH access. The graphical session is remote Xfce. It does not replace a physical monitor's login manager.

## Choose a machine

Hosted models need network connectivity and provider authorization. They need no local inference GPU. These are starting points for sizing. Test the project's largest clean build alongside the applications you plan to keep running.

| Workload | CPU | RAM | Suggested disk |
| --- | --- | --- | --- |
| Small workspace, one build at a time | 2–4 vCPU | 4–8 GiB | 40–100 GiB SSD |
| Daily development with several hosted agents | 8 dedicated vCPU | 32 GiB | 500 GiB NVMe |
| Large projects on a dedicated PC | 12–16 cores | 64 GiB | 2 TiB NVMe |

The initial installation needs at least 3 GiB RAM and 16 GiB free **after** base packages, plus room for provider downloads, SDKs and upgrades. Plan for at least 30 GiB free before starting. The current tool archives and their expanded files need about 7.2 GiB of staging space on a fresh machine, plus a 3 GiB system reserve. Reused versions are verified in place. Use an extra filesystem or expand the workspace for large projects. Capacity settings reserve host memory and cap compiler parallelism. Service weights favor T3 and the console when they need CPU. Independent projects can run concurrently in the queue. CI can use the available cores when interactive work is idle.

Run `aos resources` from the process that will launch the work. The `local` section describes foreground commands. The `build_*` fields describe the separate verification worker. They can differ on the same host. Agent OS reads the applicable [cgroup v2 limits](https://docs.kernel.org/admin-guide/cgroup-v2.html) through the parent hierarchy. Memory estimates use the tighter of `memory.high` and `memory.max`, subtract current usage and allow for clean cache. They reserve shared, dirty, mapped and writeback pages. CPU quota, available tasks and 10-second memory and I/O pressure can also reduce concurrency.

A Linux task can be a thread or a process. For example, several browsers inside one test can exhaust the task limit while using less than half the worker's memory. Native installs allow 64 tasks for each started 256 MiB of the worker's memory limit, with a minimum of 384 and a maximum of 2,048. The parent slice allows 1,152 additional tasks so a full worker leaves the same headroom for interactive services. CPU quotas, build slots, memory and swap limits are separate. A tighter limit on an ancestor can still apply.

Preview a two-CPU host with 3,819 MiB of usable RAM by running `os/native/resources --plan 2 3819` from a checkout. It prints the proposed settings without writing to the system. On an installed machine check `systemctl show agent-worker.service -p TasksCurrent -p TasksMax`. If a browser or compiler cannot start a thread, compare `pids.events` in the worker's cgroup before and after the job. A rising `max` counter indicates failed task creation at the limit. Use `worker_tasks` for the peak number of tasks per worker and `coordinator_tasks` for any shared parent. A high task ceiling alone cannot ensure that more workers will fit.

The minimum service headroom depends on the kind of job.

| Job | Minimum free in the service | Additional check |
| --- | ---: | --- |
| Direct builds and Git verification | 640 MiB | Build slots are sized for a compiler. |
| Direct Python unittest, pytest, Ruby, PHP, Perl, Lua and Bash checks | 320 MiB | Each uses one worker slot. |
| A queued CI pipeline | 64 MiB | Every step must fit the current budget after reserves. Missing memory estimates cost 128 MiB each. |

These jobs wait when the host has under 640 MiB available RAM, the worker has fewer than 12 spare task slots, the workspace has under 768 MiB free, the host filesystem has under 2 GiB free or pressure is high. Map and diff checks can still run. Inspect `restriction`, `script_restriction` and `ci_restriction` in `aos resources`. The CI entry in `aos capabilities` also exposes `resource_hold`. A clear general hold does not guarantee that a specific graph fits.

An idle worker with a blocked queue briefly watches [memory](https://docs.kernel.org/admin-guide/cgroup-v2.html#memory-interface-files) and [task](https://docs.kernel.org/admin-guide/cgroup-v2.html#pid-interface-files) counters at constrained levels of its cgroup hierarchy. A drop can bring the next full check forward. Only a fresh admission decision can start work. The extra reads slow down over time and stop during prolonged holds. The worker opens no counter watches for an empty queue. [Queue and launch checks](ci.md#wait-for-temporary-capacity) cover different parts of startup.

For foreground work, `aos plan` forecasts which steps can overlap. It accounts for CPU affinity and fractional quotas, reserves memory, and budgets shared task slots. See the [planning examples](agent-workflow.md#run-independent-commands-and-verify-the-result). The planner cannot enforce a child's memory estimate. Small service budgets on a running host do not lower the full installation requirements.

## Choose an operating mode

The default is `both`. Pass `agents`, `ci` or `both` as the optional third argument to `os/native/install`. The SDK, private console, project browsing and signed updates stay available in every mode. Mode selection controls service startup and admission. It leaves installed packages, worktrees, accounts, configuration and retained results in place.

| Administrator command | Active workloads |
| --- | --- |
| `sudo agent-mode agents` | T3 Code, its private gateway and on-demand desktop. The durable worker stops. CI execution and new queue submissions are disabled. |
| `sudo agent-mode ci` | Verification worker and CI. T3, the gateway and desktop activation stop. Use the Mac CLI to clone trusted repositories or follow jobs. |
| `sudo agent-mode both` | Both roles with shared memory, task limits and CPU priorities. |
| `sudo agent-mode status` | Read the persisted selection. The unprivileged equivalent is `aos mode`. |

Use an administrative SSH session for a switch. Finish jobs and turns, close T3 clients and terminals, then end any idle desktop after saving work. The T3 gateway can remain active briefly after a disconnect. The operator command refuses a busy host or pending maintenance. It closes entry points, changes one atomic selector and verifies the expected services. A failed transition restores the previous mode. The manager recovers an interrupted transition at boot or on the next maintenance pass. Reboots and signed upgrades preserve the selected mode.

The background worker masks the interactive GitHub, SSH, GnuPG, T3, Codex and Claude directories. Some optional credential files are masked when present at service startup. Use separate CI credentials for private dependencies. All roles still use the same workspace identity. Only run trusted jobs here. See [systemd filesystem restrictions](https://man7.org/linux/man-pages/man5/systemd.exec.5.html) and the [CI trust model](ci.md).

## Prepare a new installation

Keep a separate administrative SSH route and console recovery option. Back up the host and verify a restore first. Use a reviewed checkout matching a release tag, including the public signing key. Confirm the key fingerprint over a channel you already trust. A key supplied by the same untrusted download provides no independent identity check.

On the client, verify the host key independently and add it to your known hosts using OpenSSH. Then run the following from the checkout, substituting your host.

```sh
./scripts/connection-profile workstation.example.org
scp "$HOME/.config/agent-os/connection.pub" admin@workstation.example.org:
./scripts/install-mac
```

The Mac installer needs Xcode Command Line Tools. The connection profile uses an SSH identity solely for the workstation. Transfer its public key only. Keep the private key in the local user account. Protect the client with disk encryption and screen locking.

On the server, put the three [release assets](https://github.com/Clensh/Agent-Operating-System/releases) together in a fresh directory. From a trusted checkout, as the administrator, run the following. Substitute the absolute paths to that directory and the client public key.

```sh
python3 -IB os/update/verify /srv/agent-os-release
sudo ./os/native/install /srv/agent-os-release /home/admin/connection.pub
sudo ./scripts/check-host
sudo systemctl get-default
sudo systemctl status agent-os.target agent-boot.service
sudo agent-mode status
```

Verify that the reported commit is the one you reviewed. The verification command checks a temporary copy and executes no downloaded programs. The installer repeats verification and imports the verified contents from private storage.

Use a fresh install once. The installer refuses an occupied workspace or conflicting identities. It reserves UID/GID 48171 for `agent` and 48170 for `aos-connect`. It installs Xfce, development tools and an ESR browser, provisions the compressed workspace, installs the signed runtime, checks the private sockets and sets the default target. It keeps distribution package compatibility, the bootloader, SSH administration and existing network interfaces. No reformat is needed.

The connection account has a forced command for short-lived sign-in grants. To replace a lost client key, keep an independent administrative session open and run `sudo ./os/native/authorize /absolute/path/to/new.pub` on the host. This replaces the connection key for new sessions. Close existing tunnels separately. Its forwarding configuration is tied to the two local Unix sockets. The grant is exchanged for a tab session. The session expires after 24 hours. Open another tab from the launcher to sign in again.

## Use another SSH client

On Linux or macOS with OpenSSH, run `scripts/connection-profile` as above and authorize its public key during installation. Keep the following tunnel running.

```sh
ssh -F "$HOME/.config/agent-os/config" -N -T -o ExitOnForwardFailure=yes \
  -L 127.0.0.1:4710:/run/agent-os-link/console.sock \
  -L 127.0.0.1:4773:/run/agent-os-link/t3.sock agent-os
```

Open [the local console](http://127.0.0.1:4710/). In another terminal, copy a one-time code directly from SSH, then paste it into the sign-in field within 60 seconds. Use a private client and keep these codes out of clipboard history.

```sh
# On Wayland with wl-clipboard
ssh -T -F "$HOME/.config/agent-os/config" agent-os | wl-copy --paste-once
# On macOS
ssh -T -F "$HOME/.config/agent-os/config" agent-os | pbcopy
```

The Mac launcher handles login and reconnect for you. Never publish these ports through a reverse proxy. The Mac app creates its own tunnel, so stop a manual forward before opening the app.

## Workspace tools

Open **Agent OS** on the Mac and use the menu bar to launch T3 Code or the desktop directly. On Linux the dock opens Projects, Terminal, T3 Code, Firefox and the editor. The first launch upgrades the previous stock panel only when its saved configuration still matches. Customized panels keep their settings.

The default SDK is shared by the desktop, T3 and the worker. Use `aos capabilities` to check availability, `aos resources` to see build headroom and [the agent workflow](agent-workflow.md) for examples. The native image includes Python venv, pip, pipx and uv. Use a project environment such as `python3 -m venv .venv` or [uv](https://docs.astral.sh/uv/pip/environments/) to keep project dependencies separate from system Python.

```sh
uv venv --python /usr/bin/python3 .venv
uv pip install --python .venv/bin/python -r requirements.txt
```

Git LFS uses the workspace user's filters. After cloning a project that uses LFS, `git lfs status` shows pending changes. Use `git lfs pull` if you need to fetch large objects that were skipped during checkout.

## Verify an agent’s work

Use [the queue guide](checks.md) to submit checks, bind a test to the current checkout, follow or cancel an operation and compare evidence after another agent makes an edit. For a live project search choose **Refs** to find whole identifiers. Use **Next results** to continue a partial scan. An excerpt that changed since the search requires a fresh lookup.

## What survives a disconnect

T3, the check queue and an open graphical session run on the server. Closing the browser or disconnecting SSH leaves them running. Save changes before selecting **End session**. A reboot or power failure cannot preserve unsaved GUI memory. The worker reports interrupted work without blindly replaying it. Use Git and tested off-machine backups for durable recovery.

Private project files, tools and credentials belong to one user. Repository code running as that user can access that user's data. Project filters reduce accidental disclosure through searches. They do not sanitize arbitrary source text or provide containment for malicious projects. Use a separate machine for untrusted code.

## Recover uncommitted work

Before a risky edit, save and pause project writes. From your trusted administrative checkout, create a named local checkpoint of the workspace. Use a new name each time.

```sh
sudo ./scripts/checkpoint create before-refactor
sudo ./scripts/checkpoint list
```

To recover a regular project file, redirect it into a fresh private directory and compare it with your working tree. The tool refuses links, parent traversal and direct terminal output. It leaves the live tree alone.

```sh
recovery=$(mktemp -d)
sudo ./scripts/checkpoint read before-refactor 'Projects/my-app/src/lib.rs' >"$recovery/lib.rs"
```

These are [read-only Btrfs snapshots](https://btrfs.readthedocs.io/en/latest/btrfs-subvolume.html) of the entire agent home, including credentials and private session data. The parent directory is accessible only to the administrator. The snapshot excludes the job database, open application memory and nested subvolumes. It can contain partially written files if a writer was active. It shares the live disk and retains blocks after files change or disappear. Keep separate off-machine backups.

There is no automatic expiration. After checking that a checkpoint is no longer needed, an administrator can permanently remove that specific checkpoint with `sudo btrfs subvolume delete /var/lib/agent-os-host/volume/snapshots/aos-before-refactor`. Verify the exact name first.

## Maintenance and recovery

The workstation checks the signed stable release about every 15 minutes. T3 Code, Codex, Claude Code, Swift, Zig, both Node.js lines with their respective npm versions, TypeScript, pnpm, Yarn, esbuild, GitHub CLI, Git LFS, uv and the browser desktop client follow reviewed release pins. Binaries are staged before the quiet period. A release switch rechecks the unpacked files offline.

Once a day the manager resolves the [default Ubuntu development packages](../os/native/development.txt) against the machine’s signed APT indexes. This also repairs missing packages. New releases can extend the list. An unavailable GitHub feed leaves daily package checks for the installed release independent. Host security updates and the kernel stay under Ubuntu’s package manager. Its daily unattended updater also accepts Firefox ESR from the signed Mozilla repository. The APT preference file blocks other packages from that source. An active browser may need relaunching after a package update.

Open **System → Updates** for the most recent check, the installed release and pending versions. Expand **Ubuntu development packages** to see individual versions and holds. `aos update status` returns the same information. **Check now** or `aos update check` asks the existing manager to check the stable channel and package candidates. Repeated requests coalesce and have a two-minute cooldown. They cannot choose a URL, run an installer or override an idle check. Manual checks use a separate two-minute cache window for signed release information. APT candidates reflect the last successful index refresh by `apt-daily.timer`.

The manager waits for two minutes of observed idle time and a further minute without new work before a disruptive update. **Activating** means the final idle check passed and services are switching. A worker or CI library update briefly closes the connection gate while leaving T3 running. See [the restart rules](releasing.md#what-changes-automatically). **End session** stops a desktop when its work is saved. Closing the viewer alone leaves it running. The Mac app is installed separately using `./scripts/install-mac`.

```sh
sudo systemctl list-timers 'agent-*'
sudo cat /etc/agent-os/update.json
sudo journalctl -u agent-update.service -u agent-maintenance.service -u agent-boot.service -b
sudo systemctl start agent-update.service
```

The host check skips client probes when an update is pending. An open desktop, connected T3 client, active turn, terminal, queued job or unknown activity blocks disruptive changes. Reboots additionally wait for logins and package maintenance. To postpone maintenance, create `/etc/agent-os/hold` as root. Remove it to resume. A bootstrap change, upgrade or maintenance override is an administrative action. The console has no root command endpoint.

For a service failure, inspect `systemctl --failed` and the journal first. The boot service reconciles interrupted switches. After correcting the underlying issue, use `sudo agent-update recover` with no active work, then `sudo systemctl restart agent-boot.service` and `sudo systemctl start agent-os.target`. A health-check failure normally restores the previous release automatically. If a candidate migrated T3 data, the failed profile is preserved in `~agent/.t3.failed-SEQUENCE`. Never delete or overwrite a profile before checking the backups.

For an emergency boot without Agent OS, use the provider console to select `systemd.unit=multi-user.target` for one boot. To keep this fallback, disable the two Agent OS timers and restore the original target saved in `/var/lib/agent-os-host/bootstrap/original/default-target`. Keep `/home/agent`, the volume image and its backups intact. A fallback target does not uninstall packages. An unbootable kernel or broken host filesystem requires host-level rescue.

## Storage

`/home/agent` is a Btrfs subvolume in a bounded 12 GiB sparse image under `/var/lib/agent-os-host`. This keeps local project data compressed and limits growth. Monitor **both** free-space values on System. SQLite job records live at `/var/lib/agent-os`. The worker retains the last 200 results with bounded output and keeps request IDs to prevent duplicate work. Releases live under `/opt/agent-os/releases`. The updater retains the active release, rollback release and in-use slots.

The updater checks for 3 GiB free on the host, release and update filesystems before and after staging a newer verified release. Deleting files inside the sparse image can leave its host allocation high. When the reserve is low on the image's filesystem, the updater can [discard unused extents](https://man7.org/linux/man-pages/man8/fstrim.8.html) of at least 1 MiB. It verifies the original root-owned 12 GiB image, the exact [mount](https://man7.org/linux/man-pages/man8/findmnt.8.html) and the [loop device's backing file](https://www.kernel.org/doc/Documentation/ABI/testing/sysfs-block-loop). A different layout, including an expanded image, is ineligible.

The updater records the attempt before running the operation, limits it to 15 seconds and waits at least 24 hours before another attempt. The update still requires the measured free space to recover. It never removes project files, snapshots or caches to reach that threshold.

At a project root, run `aos storage` to count common build outputs. Try `aos storage . target` to narrow a partial Rust scan. The result includes logical size and allocated blocks. Snapshots and shared extents can retain those blocks after deletion. The tool leaves all data in place.

To grow the initial workspace, back it up first. Check the physical filesystem, loop device and mount with `df -h / /home/agent`, `findmnt /home/agent` and `sudo btrfs filesystem usage /home/agent`. Never shrink or replace the live image. A snapshot on this disk cannot protect against loss of the VPS.
