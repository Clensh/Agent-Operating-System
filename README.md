# Agent OS

**Architecture and delivery plan · proposed v1**

Run hosted Codex and Claude agents on a VPS or a dedicated PC. Connect from a desktop, browser or phone, start a build, disconnect and return to the same work. Use a graphical desktop only when a task needs one.

This repository contains the design. There is no bootable image, installer or measured performance result yet.

## What to build

Build a minimal [Debian 13](https://www.debian.org/releases/trixie/) image with a stock Linux kernel, a small Rust supervisor and the upstream [T3 Code service](https://t3.codes/docs/background-service). Ship a headless cloud image and a local installer from the same package manifest. Make the graphical session optional on both. Give Agent OS its own signed release channel through GitHub Releases in `Clensh/Agent-Operating-System`.

The performance goal is **more completed agent work per machine while the desktop stays responsive**. A hosted model generates tokens on the provider's hardware. Our opportunities are workspace creation, dependency reuse, builds, tests, browser startup and contention between jobs. Compare against stock Debian running the same T3 version on identical hardware. Handwritten assembly needs a measured hot path and a repeatable advantage over optimized Rust.

| What the user does | What the system does |
| --- | --- |
| Starts a second agent in a large repository | Gives it a separate working tree, reuses verified dependencies and avoids a second full clone. |
| Assigns a GitHub issue | Maps affected code, prepares a focused change and follows authorized review and CI work for the exact revision. |
| Loses a connection during publication | Checks the destination before retrying and preserves newer work by another contributor. |
| Runs several builds while reviewing changes | Lets builds borrow unused capacity, then reduces their parallelism when the terminal or filesystem stalls. |
| Closes a laptop or switches networks | Keeps jobs on the host. Reconnects to the existing session and shows missed activity. |
| Opens a graphical app on the VPS | Starts a private desktop session on demand. A disconnected session with unsaved work stays protected. |
| Receives a new OS release | Verifies it in the background, applies compatible changes live and automatically reboots for the remaining changes once work is safe. |

## Recommended machines

These are starting configurations for testing. Size for the project's largest build, browser use and simultaneous jobs. Hosted models require no dedicated inference GPU.

| Use | Processor | RAM | Storage | Initial build concurrency |
| --- | --- | --- | --- | --- |
| Small remote workspace | 4 vCPU | 8 GiB | 100 GiB SSD | 1 heavy build |
| Daily VPS with parallel agents | 8 dedicated vCPU | 32 GiB | 500 GiB NVMe-backed | 2 heavy builds |
| Dedicated development PC | 12–16 fast cores | 64 GiB | 2 TB TLC NVMe | 4 heavy builds |

**Start with the 8-vCPU VPS.** Prefer predictable CPU time, good small-file latency and a region close to the desktop. Test sustained I/O after burst credits run out. The build counts are starting limits, independent of how many agents are waiting for provider responses.

## Design guide

| Area | Key decision |
| --- | --- |
| [Runtime and storage](docs/runtime.md) | Give idle capacity to builds while protecting interactive work and durable data. |
| [Desktop and remote experience](docs/interface.md) | Keep T3 as the work surface. Show live sessions and recovery status even while T3 updates. |
| [Agent tools and harnesses](docs/agents.md) | Share project maps, test evidence and precise context across compatible agents. |
| [Git, GitHub and future version control](docs/version-control.md) | Use ordinary Git repositories today. Preserve a reversible migration path for an agent-oriented backend. |
| [Extension contracts](docs/extensions.md) | Introduce new tools, storage, providers and interfaces without giving extensions host privileges. |
| [Crash recovery](docs/recovery.md) | Journal accepted work, reconcile uncertain outcomes and avoid repeating external actions. |
| [System updates and security](docs/updates.md) | Verify independent releases, protect active sessions and recover from a failed boot. |
| [Implementation and validation](docs/validation.md) | Build in phases. Measure speed, correctness, compatibility and recovery on real machines. |

## What runs without supervision

Choose a policy per project. By default, agents can inspect code, prepare local changes, run approved checks and recover interrupted reads. The owner can separately enable publishing a task branch, maintaining a draft PR and merging after required checks and independent review. An unresolved conflict, missing permission or uncertain external write pauses the affected operation. Other work continues.

The first milestone is a working remote session that survives a disconnect and runs a parallel build without starving interactive work. The last milestone is an upgrade between two independently built versions with automatic recovery from an intentionally unhealthy image.
