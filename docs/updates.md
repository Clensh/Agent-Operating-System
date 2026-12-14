# System updates and security

[Plan](../README.md) · [Runtime](runtime.md) · [Interface](interface.md) · [Validation](validation.md)

**Download and verify automatically.** Activate live where supported. When a reboot is necessary, automatically reboot once all work is safe. Show the difference between downloaded, staged, active and healthy.

## What can change while running

| Component | Activation rule |
| --- | --- |
| Host web assets and compatible settings | Publish versioned files atomically. Keep existing clients on compatible assets until refreshed. Validate settings and retain the prior copy. |
| Stateless services and toolchains | Health-check a new instance, route new work to it and drain old instances. Keep in-use toolchains pinned until jobs finish. |
| T3 Code and providers | Track upstream releases separately. Test a pinned stable version with the OS. Use the supported updater under the T3 account when idle. A [T3 service restart](https://t3.codes/docs/updating) can interrupt active work. Never start two writers against the same T3 home. |
| Base OS, kernel and drivers | Stage an inactive bootable image and switch on the next safe reboot. Apply a [kernel live patch](https://docs.kernel.org/livepatch/livepatch.html) only when a trusted supplier provides one for the exact kernel. No blanket live-patch coverage is assumed. |

## From GitHub to the host

1. **Build.** Use protected source revisions, pinned dependencies and [commit-pinned Actions](https://docs.github.com/en/actions/reference/security/secure-use). Build with [mkosi](https://mkosi.systemd.io/) in disposable runners. Produce a read-only root image, signed unified kernel image, component bundles, package inventory and build provenance. Test upgrades from the previous stable release in a VM. Pull request jobs receive no release credentials.
2. **Authorize.** Publish versioned assets to [immutable GitHub Releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) where supported. Verify [attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations) against the intended repository, revision and builder. Require independently signed [TUF metadata](https://theupdateframework.io/docs/overview/) binding hashes, lengths, architecture, channel, component compatibility and release sequence. Embed the initial trust root in the image. Keep root keys offline with a two-of-three threshold. Separate release signing from CI and renew timestamp metadata even between releases.
3. **Fetch.** Check the Agent OS metadata feed hourly with jitter and on demand. Treat GitHub as transport. Enforce size limits, metadata expiry, key rotation and rollback checks using a maintained client such as [tough](https://docs.rs/tough/latest/tough/). Persist trusted versions outside both OS slots. If offline, rate-limited or unable to establish trustworthy time, keep running the known-good version and report stale status. Never execute scripts from a branch.
4. **Stage.** A minimal installer rechecks the verified bytes in protected storage and accepts only fixed component and slot operations. Use [A/B image updates](https://www.freedesktop.org/software/systemd/man/latest/systemd-sysupdate.html) with a locally verified source. Write and verify the inactive slot before changing boot selection. Bind its [dm-verity](https://docs.kernel.org/admin-guide/device-mapper/verity.html) root hash to the signed boot image. Keep projects and T3 state on a separate persistent volume.
5. **Roll out.** Promote a candidate from test machines to a small opt-in group before general availability. Halt on boot failures, lost sessions or significant regressions. Pin the updater itself in the verified base image. A machine running agents can propose changes, but cannot approve or sign its own OS release.

## Automatic reboot interlock

Use the same admission gate for local launches, remote commands, scheduled work and provider tasks. Low CPU use is insufficient evidence of idleness.

1. **Observe.** Require 120 continuous seconds without active turns, tool calls, background builds, queued starts, interactive shells in use, transfers or unprotected user work. Respect [shutdown inhibitors](https://manpages.debian.org/trixie/systemd/systemd-inhibit.1.en.html) and operator holds. Block on unknown state. A waiting approval is safe only when durably recorded and recoverable without a live process.
2. **Notify.** Announce a 60-second countdown on every connected interface. New work or cancellation resets the timer. A disconnected graphical session with possible unsaved work blocks reboot until saved or explicitly released. A verified idle headless host proceeds without a connected operator.
3. **Commit.** Close admission under a maintenance lock, recheck workers, T3 state and inhibitors, and abort if anything changed. Hold new requests in a durable queue or explicitly reject them for retry. Flush state, record the target version, stop services cleanly and request an orderly reboot. Reopen admission on abort. Never force shutdown on a timeout.
4. **Recover.** Use [boot counting](https://systemd.io/AUTOMATIC_BOOT_ASSESSMENT/) with two trial boots and a watchdog where supported. Mark success only after local storage, supervisor, T3 and local access checks pass. External provider downtime is a degraded state. Fall back to the last authorized healthy image on repeated failure, quarantine the failed release and show the reason. Keep an out-of-band recovery path for hosts without a watchdog.

If a T3 version cannot expose trustworthy idle state or prevent new launches during the final check, defer unattended activation and show the blocker. Verify this integration first. Escalate an overdue critical update after 24 hours without silently interrupting work. Rebooting an encrypted VPS also requires a tested unattended unlock path and an independent recovery key.

### Prevent indefinite update delays

Keep deferred updates visible with the exact blocking session and elapsed time. Offer the operator a drain mode that pauses new admissions while current work finishes. A user can deliberately hold a machine for a long-running task. For installations requiring continuous access during kernel upgrades, rotate between two independently bootable hosts and route new work to the healthy host. Existing jobs must still finish or support explicit checkpoint and resume.

## Security boundaries

No system guarantees complete security. Treat these as design requirements to test.

| Risk | Required boundary |
| --- | --- |
| A repository or agent runs hostile commands | Run tools without host root, privileged sockets, update keys or unrelated homes. Restrict mounts and outbound connections. Use separate [KVM microVMs](https://firecracker-microvm.github.io/) for untrusted projects. If unavailable, require a separate VM for that trust level. Worktrees and resource limits alone provide no security boundary. |
| A paired client is stolen | Require revocable, scoped sessions, short-lived operator authorization, origin checks and device revocation. Keep administrative credentials outside agent environments. |
| A legitimate release contains a defect | Test signed recovery versions and schema compatibility. Take consistent state backups before migrations. Block incompatible upgrades until restoration is tested. Never silently discard data written after an upgrade. |
| Disk or machine compromise | Use Secure Boot and encrypted data where supported. Pin trust roots independently of downloads. Redact secrets from logs and audit operator changes. Disclose reduced protections on hosts without verified boot. |

Hosted providers receive selected context. Keep project secrets out of prompts and logs. A compromised running host or trusted signer remains a risk even with signed updates and encrypted disks.
