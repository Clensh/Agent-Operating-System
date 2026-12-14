# Agent tools and harnesses

[Plan](../README.md) · [Git and GitHub](version-control.md) · [Extensions](extensions.md) · [Release rules](updates.md)

For the installed CLI, MCP tools, language servers and default package policy see the [agent workflow](agent-workflow.md) and [operations guide](operations.md). The following sections describe the longer-term architecture.

## Upgrade Codex, Claude and other harnesses independently

Track OS, T3, each provider CLI, tool protocol and index schema separately. Detect the owning installer. Use one update mechanism per component. Test pinned candidates in a disposable workspace with synthetic credentials before promotion. Check login discovery, model listing, streaming, tool calls, cancellation, permissions, resume and T3 compatibility. Keep running turns on their current binary. Route new sessions to the tested version and retire the old one after drain. Defer in-place upgrades until idle. Quarantine failures, retain compatible state and never loosen permissions to recover. Surface expired tokens, incompatible migrations, revoked releases, rate limits and provider outages separately.

## Fast project intelligence

Build a shared, read-only Rust query service per trust domain. Expose scoped tools to both providers through a local MCP adapter. Index the base revision once through the version control interface. Overlay each workspace independently and accept unsaved editor buffers only through an authorized integration. Update changed files through filesystem events. Reconcile against the underlying backend after overflow, checkout, rename or restart.

- **Map** returns a bounded directory outline, package boundaries, entry points, test locations and dependency edges. Target a warm first page under 20 ms at p95 on 100,000 tracked files. Measure cold indexing separately.
- **Find** combines a filename prefix index, trigram text candidates and exact match verification. Fall back to a scoped ripgrep scan while indexing.
- **Trace** follows definitions, references and callers through language servers on demand. Mark uncertain dynamic links and return paths, line ranges and revision hashes.
- **Plan edits** identifies downstream consumers, concurrent changes and affected tests. Reject stale write preconditions and refresh the relevant context.
- **Verify** runs formatting, type checks and targeted tests, widens to the full suite when impact is uncertain and returns reproducible failures with exit status. Never equate a partial run with full coverage.

Exclude secrets, generated trees, oversized binaries and out-of-root symlinks. Enforce access on every query. Bound index memory and disk, suspend indexing under pressure and fall back to direct reads on corruption. Test sparse repositories, submodules, case collisions, concurrent edits and deleted files. Measure correctness against fresh scans alongside latency.

## Improve the change before publishing

1. **Gather the smallest useful context.** Return the task's acceptance criteria, the nearest applicable project instructions, relevant symbols, their consumers and example tests. Cite paths, ranges and version IDs. Allow the agent to request more context. Refresh only changed sections when another agent writes a file.
2. **Establish a baseline.** Reproduce the reported failure in a disposable workspace when possible. Record pre-existing build failures separately. For a bug fix, prefer a regression test that fails on the original revision and passes on the candidate. Keep execution logs scoped to the task.
3. **Check the interfaces.** Identify changes to public APIs, schemas, configuration, permissions, migrations, lockfiles and generated artifacts. Run downstream compatibility checks and migration rollback tests where relevant. Require wider verification if dynamic dispatch or missing dependencies make impact uncertain.
4. **Reuse trustworthy work.** Coalesce equivalent pure builds or tests within one trust domain. Key results by actual inputs, including uncommitted content, dependencies, configuration, platform, test selection, environment and toolchain. Never reuse a pass across unknown inputs, changed permissions, flaky tests or external side effects. Keep required remote checks authoritative.
5. **Bound self-repair.** Group failures by signature. Send the agent the first relevant diagnostic and the smallest reproducible command. Stop repeating the same unsuccessful fix after two attempts. Preserve the best verified candidate and evidence. Never weaken a test, skip a hook or disable a check just to produce a green result.
6. **Hand off cleanly.** Record the intended change, workspace generation, patch fingerprint, checks actually run, unresolved risks and the next safe action. A replacement harness can reconstruct the task from these facts without reading another provider's private session files.

When the provider or toolchain changes during a task, pin existing evidence to its original inputs. Recheck the candidate before trusting a resumed action. The full workflow is in [Git and GitHub](version-control.md).
