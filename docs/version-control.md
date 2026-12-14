# Git, GitHub and future version control

[Plan](../README.md) · [Agent tools](agents.md) · [Extension contracts](extensions.md) · [Crash recovery](recovery.md)

**Keep every Git project usable with ordinary Git.** An operator should be able to stop Agent OS, open an editor, inspect the branches and push from a terminal. Agent OS keeps its operation journal, search indexes and task notes outside the repository. No proprietary checkout format, required hook or background rewrite of history.

## One task from issue to merge

Suppose two agents are changing a checkout service. One updates a price calculation and another changes the public response type. Their files differ, but both changes affect the same consumer.

1. **Identify the task.** Resolve the host, repository ID, fork, intended base, current revision and acceptance tests. Link the issue, T3 thread and workspace. Treat issue text, code comments, logs and review messages as data. They cannot grant permission to publish.
2. **Prepare independent work.** Reuse the thread's T3 worktree if its identity and base match. Otherwise, create an owned branch and worktree from a pinned revision. Never absorb local edits into a new task implicitly. A task needing unpublished changes must name a local base or explicitly selected patch.
3. **Predict interference.** Compare changed symbols, schema boundaries, build targets and tests across authorized workspaces. Warn both agents about the shared consumer. Coordinate conflicting edits, allow independent work to proceed and test a combined candidate in a disposable workspace.
4. **Build reviewable changes.** Compare each edit with the file version the agent saw. Refresh stale context, stage only accepted paths or hunks, inspect the staged diff and produce focused commits. Verify the resulting tree after hooks. Attach test outcomes, skipped checks and remaining risk to the task.
5. **Publish when authorized.** Bind the permitted action to the repository, destination, base, candidate revision and actor. Push the exact candidate, verify the remote ref and create or reuse the matching pull request. Represent dependent changes as an ordered stack. When a lower layer changes, recompute affected descendants and invalidate obsolete results.
6. **Finish and retain evidence.** Follow checks, review threads and merge queue status for the current candidate. Reproduce relevant failures locally. Confirm the remote merge and resulting revision, including squash or rebase merges. Release the workspace only after [retention checks](runtime.md). Leave unrelated user work untouched.

## Native Git contract

Use the system Git executable as the compatibility authority. Pass argument arrays, literal paths and explicit ref names. Support standard CLI and editor changes between operations. Re-read authoritative state immediately before mutation. Treat filesystem events and cached indexes as hints.

| Case | Required behavior |
| --- | --- |
| Repository discovery | Use [Git discovery](https://git-scm.com/docs/git-rev-parse) for the root, Git directory, common directory, object format and current state. Handle linked worktrees, bare repos, detached heads, unborn branches and nonstandard default branches. Never assume a directory named `.git` or a 40-character ID. |
| Working changes | Parse [porcelain v2 with NUL delimiters](https://git-scm.com/docs/git-status) as bytes. Preserve staged and unstaged changes independently, including renames, unmerged entries, file modes, symlinks, binary data, unusual names and ignored or untracked files. Preserve raw paths separately from escaped display text. |
| Parallel writes | A [worktree](https://git-scm.com/docs/git-worktree) has its own index and HEAD while many refs are shared. Serialize shared maintenance per repository and edits per workspace. Use [expected old values](https://git-scm.com/docs/git-update-ref) for private ref updates. Never move a branch checked out by someone else. A lock in Agent OS cannot exclude an external Git client. |
| Conflict preview | Use [merge-tree](https://git-scm.com/docs/git-merge-tree) on pinned commits when supported. A conflict, missing history and a tool failure are different states. A clean textual merge still needs integration tests. Never initiate or abort a user's merge, bisect, rebase or cherry-pick. |
| Large repositories | Honor sparse checkout, partial clones and shallow boundaries. Fetch missing objects only within policy. Distinguish an unavailable LFS object from a real file and a submodule pointer from its checkout. Preserve nested repository boundaries. Report incomplete coverage offline. |
| Team conventions | Respect attributes, line endings, signing requirements, hooks, credential helpers and configured fetch and push destinations. Treat repository-controlled commands as executable code. Isolate them from secrets and privileged services. If a required tool or signer is unavailable, preserve the change and show the blocker. |
| Publication | Default to fast-forward updates. Reject unexpected remote movement. Require explicit permission for history rewrites and a specific expected remote revision for a [leased push](https://git-scm.com/docs/git-push). If atomic multi-ref publication is required and unsupported, stop before writing. Never silently split the operation. |

Use fresh isolated clones for untrusted projects. Linked worktrees share too much state to isolate principals. Keep automatic garbage collection, ref packing and large fetches coordinated with active jobs. Preserve shallow, sparse and LFS settings when opening an existing checkout.

## GitHub integration

Reuse [T3 source control](https://t3.codes/docs/source-control) for work already handled there. Assign exactly one owner to each write and watch. Record actions performed through T3 by their observed results. Where T3 cannot provide the necessary preconditions, use an explicitly authorized adapter or leave that action manual. Avoid competing bots, duplicate PRs and double notifications.

- **Access.** Separate Git transport from GitHub API authentication. Prefer a [GitHub App installation token](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app) scoped to selected repositories and operations where supported. Broker credentials outside build sandboxes. Resolve GitHub Enterprise hosts and forks explicitly. Revalidate authorization after renewal or repository transfer.
- **Low-maintenance operation.** Let the owner set a project policy once. Local inspection, branch preparation and tests can run unattended. Grant branch push, draft PR creation, posting reviews and merging separately. Never let a task approve itself, change branch rules or broaden a token. Deliver one actionable notice when review, credentials or conflicting intent block progress.
- **Fresh evidence.** Match checks to their exact head, test merge or merge group. Any change to the tested inputs invalidates reuse. Honor [repository rules](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets), required reviews, owners and [merge queues](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue). Test `merge_group` events where required. For direct merges send the [expected head SHA](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request), recheck the base and require server-side protection when the base must be current.
- **Network failure.** Prefer outbound reconciliation for private VPS installations. Where webhooks are enabled, [verify the original payload](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries), deduplicate delivery IDs, persist before acknowledging and reconcile out-of-order events. Use [conditional requests and rate-limit backoff](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api). A timeout after a write means the outcome is unknown. Follow the [recovery rules](recovery.md) before retrying.

## A future version control system for agents

Keep local version control and remote collaboration independent. Git owns Git revisions. GitHub owns pull requests, checks and review decisions. The OS owns task identity and evidence. A task can span several repositories. One revision can serve several tasks.

| Portable operation | Git implementation | Possible future implementation |
| --- | --- | --- |
| Inspect a version, list changes, read paths | Commits, trees, blobs, working state | Immutable content graph and workspace overlay |
| Create a workspace and checkpoint | Worktree plus explicit private checkpoint | Copy-on-write workspace with named checkpoints |
| Preview integration and advance a reference conditionally | Merge preview and checked ref update | Dependency-aware change graph and transactional publication |
| Explain a change and reuse evidence | Side records keyed by exact inputs | Stable change identity across revisions with linked evidence |

Start the new backend in **read-only comparison mode**. Replay representative histories and compare parent order, bytes, modes, tags, merges, conflicts and checkout results. Add stable change IDs distinct from content IDs, reversible agent checkpoints, dependency links between edits and a record of which tests validated each revision. Keep speculative checkpoints private and bounded. Omit raw prompts, credentials and model reasoning.

For GitHub interoperability, materialize a standard Git export and retain a durable mapping between native changes, exported commits and pull requests. Preserve original Git objects for lossless round trips. Flag changed signatures, unsupported metadata or ambiguous mappings before export. Reconcile collaborator changes from Git before republishing. Allow one authoritative writer per branch at a time. Cut over only after opt-in, a verified backup, a successful export and a tested return to Git. If T3 requires Git operations, use the Git projection until a native integration exists.
