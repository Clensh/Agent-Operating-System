# Extending Agent OS

[Plan](../README.md) · [Version control](version-control.md) · [Recovery](recovery.md) · [Validation](validation.md)

Keep the trusted core small. It owns identity, permissions, resource admission, the durable job record and release verification. Give replaceable components narrow operations. A new search engine, agent harness or version control system should require changes only to its adapter and tests.

## What can be replaced

| Interface | Responsibilities | Behavior if absent or unhealthy |
| --- | --- | --- |
| Version control | Read a revision, inspect working state, checkpoint, diff, preview, publish conditionally | Preserve files and allow plain file inspection. Disable unsupported writes. |
| Repository hosting | Issues, PRs, review threads, policies, check runs, queues and remote identity | Keep local development working. Mark remote state stale. |
| T3 and provider harnesses | Discover capabilities, start, stream, cancel, resume, report readiness and versions | Keep the transcript and pending decisions. Switch providers only under the project's data policy and explicit authorization. |
| Project tools | File search, syntax trees, language servers, dependency maps and test discovery | Fall back to scoped filesystem reads and broader verification. |
| Execution and storage | Launch jobs, enforce limits, snapshot workspaces and account for storage | Refuse work that requires unavailable isolation. Use ordinary copies only when space and permissions permit. |
| Resource policy | Recommend build slots, cache eviction and background priority | Restore conservative built-in limits. The core retains final authority. |
| Interface and transport | Render snapshots, subscribe to events, send authorized commands | Keep the local console available. Clients cannot issue new privileges to themselves. |
| Release source and diagnostics | Supply candidate bytes or consume filtered events | Keep the previous version running. Extensions cannot change the verification policy. |

Use ordinary Rust modules for inexpensive trusted local operations. Start independently updated or third-party adapters in restricted processes on demand. A local Unix socket with authenticated peer identity, bounded length-prefixed messages and a versioned schema avoids loading arbitrary code into the supervisor. Batch directory queries and stream bounded pages. Keep the hot index in its owning process. Measure serialization overhead before adding shared memory.

## Contract for each adapter

1. **Declare.** A verified manifest lists identity, version, supported protocol range, capabilities, required permissions, resource budget, health check, state format and compatible rollback versions. A request for additional authority requires a separate policy change. Project files cannot install a privileged adapter.
2. **Negotiate.** Select a common protocol major and feature set. Permit additive optional fields. Reject unknown required fields, permissions and operations. No common version means an explicit unsupported result. Keep the previous compatible adapter available.
3. **Invoke.** Each request carries a scoped handle, operation ID, deadline, expected revision or generation and bounded input. The core derives the actor and workspace from authenticated context. Never trust a caller-supplied path, account or permission flag as proof of access.
4. **Report.** Include result version, input identity, completeness, diagnostic evidence and continuation cursor. Distinguish stale inputs, unsupported operations, policy refusal, temporary unavailability and uncertain outcomes. Never translate missing data into a successful empty result.
5. **Replace.** Test new releases in isolation. Compare read-only results on recorded inputs. Route new work to a healthy candidate after compatibility checks. Keep in-flight jobs on their original version until drain. Revoke handles when a job ends. Quarantine repeated failures.

### Example integration

An alternate version control adapter can advertise `read_tree`, `diff` and `checkpoint` without supporting `publish`. The project map and test planner should work immediately. The UI disables publication and explains which capability is missing. A Git export can later supply publication through the existing GitHub adapter. See the [migration path](version-control.md#a-future-version-control-system-for-agents).

Use opaque version IDs qualified by backend and repository. Distinguish a logical change, immutable revision, mutable workspace generation and remote review. Cache content by digest inside the authorized trust domain. Cache decisions only with their complete input identity, including policy and tool versions.

## Admission tests

Every implementation runs the same contract tests for supported operations plus fixtures for its specific semantics. Exercise old and new clients, cancellation, oversized responses, duplicate request IDs, ambiguous completion, state migration, revoked permissions and a process dying midway through a request. Run a fault-injecting in-memory backend alongside native Git to catch assumptions about branch names, object IDs, filesystem paths or mandatory GitHub availability.

Introduce an extension only when its fallback works with the component stopped. Avoid adding extra background services to every installation. Measure startup cost, resident memory and tail latency with each optional component enabled and disabled.
