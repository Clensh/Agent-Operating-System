# Crash recovery and unattended operation

[Plan](../README.md) · [Git and GitHub](version-control.md) · [Updates](updates.md) · [Validation](validation.md)

**After a crash, continue from verified progress.** Preserve unfinished work, avoid duplicate external actions and tell the operator exactly what remains uncertain. This design applies to operations managed by Agent OS. An arbitrary command launched directly in a shell cannot acquire these guarantees retroactively.

## Durable ownership

- Store the supervisor's journal separately from T3 and provider data. Use a single local writer with a maintained [SQLite WAL](https://www.sqlite.org/wal.html) build containing the WAL-reset fix, [FULL synchronization](https://www.sqlite.org/pragma.html#pragma_synchronous) on every writer connection and bounded checkpoints. Keep it on local storage with working flush semantics. Hold no database transaction open across a network request.
- Commit the job ID, request fingerprint, owner, policy scope, state and next action before acknowledging a request. Reuse an ID only for the same actor and identical request. Persist the result and notification together. Publish events after commit. A reconnecting client can recover missed events from durable state.
- Keep large artifacts outside the journal. Write to a temporary file on the same filesystem, flush, atomically rename, sync the containing directory and only then record the digest. Preserve referenced checkpoints. Recover unreferenced artifacts conservatively after a crash. Never journal credentials, full prompts or arbitrary environment dumps.
- Run long jobs in separately supervised units where supported. Record the boot ID, unit invocation, workspace and ownership generation. On restart, reattach to a verified live worker. A reused PID is insufficient. A worker that loses its generation cannot write through the broker. Check the original operation before granting another worker ownership.

## Recovery by operation

| Interruption | Recovery action |
| --- | --- |
| Before accepting work | The client can resubmit the same ID. Return the existing job if the transaction already committed. |
| During search, indexing or a disposable test | Discard incomplete output. Retry from immutable inputs within budget. Treat tests with external side effects as writes. |
| During file edits or a commit | Compare recorded before and after fingerprints with actual files, index and refs. Continue only on a proven match. Preserve unexpected edits and show a three-way diff. Never use a blanket reset, clean or stash. |
| After pushing but before saving the response | Query the exact destination ref. If it matches, record success. If it advanced, inspect ancestry and remote history. If the result is ambiguous, keep publication paused. |
| After creating a PR, posting a comment or merging | Look up the original operation, repository, actor, head, base and remote object. Reuse a confirmed result. A missing response or an empty eventually consistent query is insufficient reason to repeat a write. |
| During a provider turn | Ask the owning harness whether the session is running or resumable. Respect [T3 restart behavior](https://t3.codes/docs/updating). Never let both T3 and the supervisor restart the same turn. Preserve pending approvals. If unsupported, offer a checkpoint with the last verified action. |
| During an OS update | Resume from the [verified slot and health record](updates.md). Reconcile queued launches before admitting new work. A reboot ends live processes unless a specific checkpoint mechanism restores them. |

### Example of a lost response

An agent publishes commit B and the VPS loses power before recording success. On boot the journal still shows a pending push. The worker checks the repository and remote branch. If B is present, it records the observed effect and looks for the matching PR. If another developer has pushed C, it preserves C and refreshes the comparison. If GitHub is unreachable, work on unrelated local tasks continues. It never force-pushes B to make the screen look current.

## Contain failures

Use [systemd watchdogs](https://manpages.debian.org/trixie/systemd/systemd.service.5.en.html) based on forward progress and [restart limits](https://manpages.debian.org/trixie/systemd/systemd.unit.5.en.html). Start with three failed launches in five minutes before quarantining an optional adapter. Separate a slow external provider from an unhealthy process. Bound queues, memory, output capture, open files and retry time. Cancel cooperating workers before terminating owned processes. Cancellation cannot undo an external write.

Retry idempotent reads with jitter and a deadline. Honor provider cooldowns. Treat invalid credentials, permanent policy failures and ambiguous writes separately. Coalesce repeated notices into one incident with affected work, evidence, automatic actions taken and the next safe option. Acknowledge recovery once, then return to quiet operation.

If storage fills or the journal fails integrity checks, stop accepting mutations. Give the operator read-only diagnostics and preserve the original database and side files. Use the [online backup API](https://www.sqlite.org/backup.html) for consistent journal backups. Restore into a separate directory, verify integrity, cross-check artifacts and reconcile remote effects before resuming. Never replace a damaged journal with an empty one.

## Recovery objectives

Initial test targets are zero lost acknowledged jobs in the single-host process-crash suite, a usable status screen within 10 seconds of supervisor restart and reconciliation of known local workers within 30 seconds. Measure these separately from VM boot and external provider availability. For complete machine loss, target encrypted off-host backups every 15 minutes while work changes and a monthly restore exercise. Show the last verified backup age. A local journal alone cannot recover a lost disk.
