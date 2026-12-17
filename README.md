# Agent OS

A private workstation for agents and continuous integration on a VPS or x86-64 PC. Run T3 Code with hosted Codex and Claude Code, use the machine for CI alone, or share its resources between both. The desktop starts on demand. Disconnect your laptop and come back to the same work.

**Agent OS runs directly on Ubuntu 24.04 LTS.** It uses the host kernel, systemd and hardware drivers, sets `agent-os.target` as the default boot target and adds an independently signed release channel. The native installation preserves existing host services. The Debian image in `os/host` is a separate staging option. There is no bare-metal ISO or custom kernel in this release.

## Open your workstation

On a configured Mac, launch **Agent OS** from Applications. The menu bar icon opens the console, T3 Code or the Linux desktop. It also reconnects or closes the private tunnel. The console follows the Mac’s light or dark appearance. The console and T3 use local loopback addresses through SSH. No public dashboard, T3 or VNC port is required.

1. Choose **Open T3 Code** to work on a project. Choose **Open Desktop** in the Mac menu for Xfce, a terminal, Firefox and a file manager. Closing a tab preserves the desktop. **End session** closes its applications and releases memory.
2. Open **System** and check sign-in. In a terminal on the workstation, sign into the providers you use with `codex login --device-auth`, `claude auth login` or `aos github login`. Credentials stay in that account.
3. Clone repositories directly under `~/Projects`. In **Projects**, choose a working tree, inspect its map, find files or symbols, read an excerpt and queue a check. **Jobs** shows the result even after disconnecting.

See the [installation and recovery guide](docs/operations.md) for a new host, the terminal client, storage limits and administrative controls. An operator can [checkpoint and recover uncommitted files](docs/operations.md#recover-uncommitted-work) without resetting a Git working tree.

### Connect GitHub

On a configured Mac, run `agent-os github login`. The [Mac installer](scripts/install-mac) includes this command. To add it to an existing SSH setup, run `./scripts/install-mac-cli` with `~/.local/bin` on PATH. The command displays a one-time code and opens GitHub in your browser. Approve only the code you just requested. `agent-os github status` checks the account and Git HTTPS helper. Use `aos github login` or `aos github status` on the workstation itself.

The Mac uses a fresh SSH grant. GitHub CLI handles the token on the VPS and [may store it in a file on headless systems](https://cli.github.com/manual/gh_auth_login). Only use this with a trusted workspace. The background worker masks the interactive account’s GitHub config. Run `gh auth logout --hostname github.com` on the workstation to remove local credentials. Revoke the grant separately in GitHub settings if needed.

## Run CI

If the project already has a test command, [run it on the current machine](docs/ci-exec.md) with `aos ci exec -- npm test`. Use `aos ci exec --plan -- npm test` to inspect the available capacity. Keep your own arguments, reporting and exit code. This also works for Python, Rust, Go and other executables.

For a command with sequential phases, [size workers for each phase](docs/worker-pools.md#when-phases-need-different-resources). This lets lighter tests use available CPUs while keeping a smaller browser pool. The console previews each count and shows the worker range during the job.

On a configured Mac, `agent-os ci` checks that the same-named VPS checkout matches the clean local commit, queues the pipeline and follows its result. Use `agent-os ci PROJECT` to check the current files in a trusted VPS project. To follow an accepted job from another terminal, run `agent-os ci --resume JOB_ID`. To add a project first, run `agent-os github clone OWNER/REPO`. This creates a new shallow checkout on the workstation. Sign in once for private repositories.

In a trusted project on the workstation, run `aos ci init` once if it has no manifest. Review the generated file, then use `aos ci plan`, `aos ci run --summary` or `aos check ci`. The console previews the work in **Projects** and shows live steps in **Jobs**. The first failing group appears while independent tests continue. The [CI guide](docs/ci.md) covers GitHub Actions, selective checks and preparing a proposed edit. The [test execution guide](docs/test-execution.md) shows how to measure individual groups, overlap independent checks across languages and build fresh test data once. Writers get private copies. Readers can [share one file](docs/test-execution.md#let-readers-share-one-file) on Linux. For generated outputs, [compare the whole stream](docs/test-execution.md#check-binary-output-directly) or use the byte matcher from `aos ci sdk`.

For tests that scan byte buffers, [run selected reductions and byte searches in Rust](docs/native-bytes.md) through the Node adapter, Python imports, C library or a streaming command. On Linux, try `aos ci exec --native-bytes -- node --test packets.test.mts` on a direct Node command. Check [both per-test and whole-command times](docs/benchmarks/0.9.24.md) before opting in for a step. Keep coverage and profiling runs on the original path.

Both roles start by default. An administrator can switch an idle host with `sudo agent-mode ci`, `sudo agent-mode agents` or `sudo agent-mode both`. Read the current setting with `aos mode`. See [operating modes](docs/operations.md#choose-an-operating-mode) for the services each mode keeps running.

## How agents use it

The same Rust implementation serves the `aos` command, project tools in the console and a local MCP server registered with Codex and Claude. Run in a Git working tree. Start with the [agent workflow](docs/agent-workflow.md). The [shared check queue](docs/checks.md) has 19 built-in runners and accepts other tools through a project's CI manifest. The console shows which match the selected checkout.

The read-only catalog includes 32 tools. [Batch several impact queries](docs/agent-workflow.md#read-related-files-together) with a verification plan to share a single pass through the project's imports. An agent can follow imports from a changed file to likely tests, locate a failing assertion, preview a multi-file repair, then verify the exact Git inputs. Use the terminal to apply edits and the terminal or authenticated console to run checks. See [the measured costs and limits](docs/performance.md).

```sh
aos guide
aos mode
aos github status
aos capabilities
aos tools
aos resources
aos storage . target
aos map
aos packages
aos tree src
aos find router
aos symbols dispatch
aos refs dispatch src
aos trace dispatch,serve src
aos grep 'fn dispatch'
aos outline src/protocol.rs
aos context src/protocol.rs
aos lines src/protocol.rs 1-3,10
aos deps src/protocol.rs
aos impact src/protocol.rs 3
aos read src/protocol.rs 10
aos git
aos fingerprint
aos review
aos hunks src/protocol.rs
aos test-plan
aos history src/protocol.rs
aos worktree investigate
aos pr
```

`aos tree` pages through immediate children using the sorted path list. `aos review` reports staged and unstaged line counts separately, with explicit binary markers. For a stable read, pass the SHA-256 from `file_context`, `trace_symbols` or a code search’s `file_hashes[path]` to `read_excerpt` as `expected_sha256`. Continue at `next` with the same hash. Check `truncated_lines` before relying on long lines. The terminal equivalent is `aos read PATH FIRST_LINE SHA256`.

Use `aos refs NAME` to find whole identifiers, including declarations, mentions in comments and test code. Verify what each reference means. Restrict `refs`, `symbols` or `grep` to a directory to avoid scanning unrelated packages. To continue, pass the returned `next` token after the directory, as in `aos refs dispatch src "$next"`. Use `.` for the whole tree. A page may be empty and still have a continuation. A change to the visible path list or a change to the file being resumed partway through invalidates the cursor. Restart after edits to other files. A multi-page search observes live files and skipped files remain unverified.

Use `aos trace NAME[,NAME...] [DIRECTORY] [CURSOR]` before changing several related identifiers. The `trace_symbols` MCP tool accepts a `symbols` array of 1–12 distinct names. It scans files once per page and groups matches by file, with a SHA-256 digest, likely test paths and matching line counts. Each symbol includes up to eight sample lines and eight likely declaration locations. The samples contain line numbers only. Comments and strings count. Use `aos refs` or `read_excerpt` to check the code. Follow `next` with the same names in the same order and the same directory. Check `skipped` for unreadable files and `project_map.excluded` for paths removed by the inventory filter.

`aos worktree` creates a sibling checkout from a specific commit. `aos pr` compares GitHub's PR head with local HEAD before and after the request. Both are explicit CLI operations. The MCP tools are read-only and local. All repositories remain standard Git working trees.

Use `aos fingerprint` or the read-only `git_fingerprint` tool at the Git root to compare a checkout before and after a task. It combines the revision, staging information and contents of changed and untracked files. A null digest means the comparison is incomplete. Conflicts, dirty submodules, links, excluded paths and files over 512 KiB can cause this. The reader stops at 512 records or 16 MiB of data. It treats renames as deletion and addition. A status report above 2 MiB returns an error.

Run `aos check rust`, `aos check python` or `aos check npm` on a trusted workstation checkout. Pass `--expect SHA256` from `aos fingerprint` to prevent a test from starting on different Git inputs. Afterward use `aos evidence` or the read-only `verification_status` tool to compare the latest result per runner against the current files. See [check commands and limits](docs/checks.md).

The Rust worker records accepted jobs in SQLite, prevents duplicate submissions by request ID and marks interrupted jobs for review. Checks run as the workspace user. Only run builds for code you trust. This release has a single workspace trust boundary. It is unsuitable for hosting mutually untrusted tenants.

## Updates

The root-owned manager checks [stable releases on GitHub](https://github.com/Clensh/Agent-Operating-System/releases) about every 15 minutes. It verifies the operator signature, channel, sequence, expiry and bundle digest. Compatible console changes apply live. Runtime changes, including T3 and harness pins, wait for a quiet machine. A required reboot happens automatically after an additional idle check. The previous working release is retained. [Release procedure](docs/releasing.md)

The native install includes the complete [development package list](os/native/development.txt), including browser libraries and fonts. From a trusted checkout, [check the project's Playwright engines](docs/ci.md#check-a-projects-browsers-before-a-long-run) with `aos ci browsers chromium webkit`. The manager checks those Ubuntu packages daily and installs verified changes at idle. T3 Code, Codex, Claude Code, Swift, Zig, Node.js, TypeScript and the other [pinned tools](os/runtime/tools.json) advance with signed Agent OS releases. Check **System → Updates** or run `aos update status` for installed versions. Project dependencies stay under the project’s control.

## Development

Use Rust 1.91 or later, Git, OpenSSH and Python 3.12 or later. Run `./scripts/test` for the fast offline tests. Run `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings` before publishing. The [validation notes](docs/measurements.md) separate local processing from provider latency. See [performance against ordinary Linux tools](docs/performance.md) for timings that include startup and compare with Git, a cached file list, ripgrep and the C compiler.

| Area | Source |
| --- | --- |
| Project inventory, search, context and Git | [src/project](src/project) |
| Agent protocol and tool definitions | [src/protocol.rs](src/protocol.rs), [src/tools.rs](src/tools.rs), [catalog](src/tools/catalog.rs), [tool schemas](src/tools/schema.rs) |
| CI planning, execution and build reuse | [src/run/ci](src/run/ci), [scheduler](src/run/schedule.rs), [GitHub action](action.yml) |
| Console, job queue and host sampling | [src/console](src/console), [src/jobs](src/jobs), [src/system](src/system) |
| Web client and Mac launcher | [web](web), [client/mac](client/mac) |
| Native host, services and release manager | [os/native](os/native), [os/runtime](os/runtime), [os/update](os/update) |

## Architecture and roadmap

The original design describes longer-term goals. The operations guide above describes the current implementation.

[Runtime and storage](docs/runtime.md) · [Interface](docs/interface.md) · [Agent tools](docs/agents.md) · [Version control](docs/version-control.md) · [Extensions](docs/extensions.md) · [Crash recovery](docs/recovery.md) · [Update design](docs/updates.md) · [Validation plan](docs/validation.md)
