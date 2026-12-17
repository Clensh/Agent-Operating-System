# Use Agent OS in a real checkout

Run these commands in the Agent OS terminal under the workstation account. For queued checks, use a Git working tree directly under `~/Projects`. Inspect unfamiliar code before running builds or a language server.

For existing test scripts, [preview the resource budget](ci-exec.md) with `aos ci exec --plan -- npm test`. Run the same command with `aos ci exec -- npm test`. Substitute the project’s actual test command and preserve its arguments and checks.

For a script with sequential phases, check which worker variables the project actually reads. Use [separate phase estimates](worker-pools.md#when-phases-need-different-resources) only after confirming the phases never overlap. Preserve lower user limits. Compare wall time, CPU time, memory, test identities and skips. A faster run with changed coverage needs investigation.

## Discover the available tools

```sh
aos guide
aos capabilities
aos tools
aos tools read_ranges
aos resources
aos update status
```

Codex and Claude Code use the same local `aos mcp` server. Its 32 tools are read-only. The installed command inventory and current project markers are available through `workspace_capabilities`. Check `host_resources` before parallel builds. Terminal actions run as the workstation user, subject to the harness’s normal permissions. A new session gets shared operating instructions if its global instructions file is absent. Existing instructions remain untouched.

In a project with `.aos/ci.json`, inspect the manifest and call `ci_plan` first. The preview reports the target, available budget, wave order, thread allocations and change coverage. Use `aos check ci` in a trusted checkout for a full fingerprinted result. The [CI guide](ci.md) covers overlap with patch review, temporary build outputs and the limitations of change selection.

If a test sorts only to check contents, confirm that order is irrelevant. [Check records](record-assertions.md) in a single pipe session or with `aos ci sdk --records-library`. Keep a negative test that drops one copy while repeating another. Report native counting time as well as sorting time.

If repeated parsing dominates a test, inspect how the expected value is compared. Use the [JSON checker](json-assertions.md) only for serialized bytes when object order is irrelevant, array order matters and number spelling must match. Check a deliberate mismatch, preserve application assertions and time a full run before keeping the change.

Use `aos tools TOOL` for one complete input schema and `aos call TOOL` to invoke it with JSON on stdin. The CLI and MCP share one catalog. Supply an empty object for a tool without arguments.

```sh
echo '{"path":"src/lib.rs","ranges":[{"start":1,"end":3},{"start":6}]}' | aos call read_ranges
```

## Read related files together

```sh
aos batch <<'JSON'
{"calls":[
  {"tool":"project_map"},
  {"tool":"git_state"},
  {"tool":"find_files","arguments":{"query":"protocol"}},
  {"tool":"file_outline","arguments":{"path":"src/protocol.rs"}}
]}
JSON
```

The same JSON works with the MCP `batch` tool. Group up to 16 independent reads. Identical calls reuse their result. A batch that only requests known files checks the literal paths together.

To trace a call, inspect its declaration and look for copies of a block in one pass, send the searches together. Run this from the Agent OS checkout.

```sh
aos batch <<'JSON'
{"calls":[
  {"tool":"trace_symbols","arguments":{"directory":"src","symbols":["visible_path","open_relative"]}},
  {"tool":"find_symbols","arguments":{"directory":"src","query":"visible_path"}},
  {"tool":"find_references","arguments":{"directory":"src","query":"open_relative","limit":8}},
  {"tool":"search_code","arguments":{"directory":"src","query":"path excluded"}},
  {"tool":"find_duplicates","arguments":{"directory":"src","path":"src/project/files.rs","start":1,"end":3}}
]}
JSON
```

These five calls start at the same file in the same directory, so `scans_saved` is four. Each call keeps its own limit, hash checks and continuation. A missing or stale input fails its own request. A duplicate search also reads its selected source before and after the shared scan. For an edit, pass `expected_sha256` from the last read.

Read results in input order. Continue truncated queries with their own `next` tokens. Different directories and pages beginning at different files need separate scans. Each traversal stops at its time or byte budget. Files can change during or between traversals. For related identifiers in one result, use `aos trace first,second`.

When changing two modules together, ask which files import them and which checks cover the worktree in the same request. This example works from the root of the Agent OS repository.

```sh
aos batch <<'JSON'
{"calls":[
  {"tool":"change_impact","arguments":{"path":"src/project/mod.rs","depth":1}},
  {"tool":"change_impact","arguments":{"path":"src/tools.rs","depth":3}},
  {"tool":"verification_plan","arguments":{"limit":5}}
]}
JSON
```

The two impact queries share a single import graph. If Git-visible changes require a graph for the plan, the batch also reuses it and reports two `scans_saved` instead of one. A clean checkout needs no plan scan. Use the same `directory` in multiple impact queries to narrow a large tree. Only queries at the root share the plan's graph. Each query keeps its own depth, limit and optional `expected_sha256`. A stale target fails independently. Check the reported gaps and truncation before choosing tests. Graphs expire when the batch ends. A persistent inventory can retain parsed imports for up to 4,096 files with at most eight links each. Agent OS reopens the file, checks for valid text and hashes the complete contents before reusing a matching entry. A changed file is parsed again. A refresh or inventory expiry discards the entries.

On macOS 13 and later, opening a project file can use one descriptor-relative lookup with [symbolic links forbidden throughout the path](https://github.com/apple-oss-distributions/xnu/blob/xnu-8792.41.9/bsd/sys/fcntl.h#L2142). The [kernel flag combination](https://github.com/apple-oss-distributions/xnu/blob/xnu-8792.41.9/bsd/vfs/vfs_vnops.c#L2876) is different from the one used for a single component. Older Macs and paths too long for one lookup use the existing component walk.

Keep the MCP connection open when navigating a project. A cold read of a known file can work even if a full map would exceed the 250,000-path, 32 MiB name or current memory budget. A later project-wide request always checks the full inventory. On Linux, a watched inventory expires after 30 seconds. Partial watch coverage uses a three-second expiry. A quiet connection releases the expired inventory and can be reused. Request `refresh: true` to force a new listing.

When you revisit a file in a persistent session, Agent OS can ask Git to recheck up to 16 recently requested names together. A first pass through unrelated files still uses narrow requests. The session keeps names for paging and reopens file contents on each read. Supply the previous SHA-256 when continuing a read so that a change fails the request. A refresh drops the hints. A project map, search or impact query still needs a complete inventory.

Use `aos lines PATH 1-3,9,20-24 [SHA256]` for up to 16 ranges and 80 distinct lines from one version. A range has a one-based inclusive start and end. Check `truncated_lines` for lines longer than 400 characters.

For a known file at the terminal, `aos read PATH` returns the first page with its SHA-256. A single read, outline or guarded edit asks Git about just that literal path. `aos context PATH` builds an inventory to find related files and likely tests. Use `aos outline PATH` for declarations and `aos read PATH LINE SHA256` for the next page of the original text. The outline labels the parser used. A lexical match can be a comment or string. Continue a large outline with `aos outline PATH OFFSET SHA256`.

For semantic results, run `aos inspect PATH LINE COLUMN SHA256` on a symbol in a trusted checkout. Lines and UTF-16 columns start at 1. This starts one language server on demand for Rust, Python, C, C++, Go, JavaScript, TypeScript or Swift. It returns project-local locations and hover text where available, checks the file hash again and stops the server. Check `reference_scope` before editing. A server with a cold index, particularly SourceKit, may only return highlights in this file. Those results say `file` and `partial: true`. An empty result says `unavailable`. Even a `workspace` result can miss references during indexing. Cross-check with `aos refs NAME` and run the relevant tests.

For a Swift rename or change that spans files, use `aos inspect --wait-index PATH LINE COLUMN SHA256`. It asks [SourceKit-LSP to finish indexing](https://github.com/swiftlang/sourcekit-lsp/blob/swift-6.4.3-RELEASE/Contributor%20Documentation/LSP%20Extensions.md#workspacesynchronize) before looking up the symbol. This may run project build tools. Use a trusted checkout. `index_wait_ms` is included in `elapsed_ms`. The entire inspection still has 20 seconds. On timeout, retry after the project has built or use `aos refs NAME`. An unsupported request sets `errors.synchronize` and `partial`. Other languages reject this flag.

## Scope the change before editing

| Question | Command | What to check |
| --- | --- | --- |
| Which package owns this code? | `aos packages` | Each file counts toward the nearest marked package. Follow `next` with the returned inventory hash. |
| Where does this module get its inputs? | `aos deps PATH` | Each resolved import has a target and line. Check unresolved and skipped entries. |
| Who depends on this file? | `aos impact PATH 3` | Follow each `via` and `line` to verify one likely import chain. Supply a package directory on larger trees. |
| Does another file repeat this code? | `aos duplicates PATH START END` | Select 2–32 lines and at least 16 bytes. The search trims each line's ends, preserves identifiers and literals, and excludes the selected occurrence. |
| Where did this change originate? | `aos blame PATH LINE COUNT` | A null revision marks a local change. The digest covers the current file. |
| What did I stage? | `aos hunks PATH staged` | Default scope is unstaged. Verify clipped and binary changes with Git. Continue by offset and patch digest. |
| What else changed upstream? | `aos compare origin/main` | Compares committed tips from a unique local merge base. The default tip is HEAD. Shared paths flag possible overlap. A partial response can miss paths. |

Import hints cover common single-line forms in JavaScript and TypeScript, Python, Rust, C-family headers, Ruby, Zig, CSS and PHP. Dynamic imports, aliases, build configuration, generated files and other languages can leave gaps. Reverse analysis stops after 4,096 candidate files, 16 MiB, 16,384 edges or about 350 ms. Depth is 1–4. Check `partial` and use the language server and real tests before deciding a change is safe.

Branch comparison accepts HEAD, a full commit ID, a local branch, a local remote-tracking ref or a tag. Use full names such as `refs/heads/main` when a tag has the same short name. The result identifies the two resolved commits and their merge base. Fetch separately through an authorized terminal if the local refs are out of date. Use `aos git` and `aos review` for working files.

## Preview an edit and reject a stale write

Prepare a JSON file outside the checkout with the observed file hash and exact text. Use a longer excerpt for a repeated string.

```json
{
  "path": "src/lib.rs",
  "expected_sha256": "REPLACE_WITH_FILE_DIGEST",
  "changes": [{"old": "const LIMIT: usize = 6;", "new": "const LIMIT: usize = 8;"}]
}
```

```sh
aos edit < ../edit.json
aos edit --apply < ../edit.json
aos review
git diff --check
```

Review the preview before applying. On Linux the file watcher can reuse its path list across a completed guarded replacement. Reads still reopen the file. On a watched Linux directory, writes and truncations to `.gitignore` and `.git/info/exclude` invalidate the path list even if another handle to the file stays open. Git metadata changes, ordinary moves and incomplete event sequences also force a new listing. Ambiguous, overlapping, stale or unsafe replacements fail. On a conflict, reread the file and inspect any recovery path in the error. The `edit` command changes one file.

For changes across 1–12 files, put one such object per distinct path in an `edits` array. Use the same input for the read-only `preview_edits` tool and the approved terminal command. Keep the serialized request within 128 KiB, including the protocol envelope. Each target must be an existing small regular file with one link. Each original string must occur exactly once, and replacements must be disjoint.

```sh
aos patch < ../edits.json
aos patch --apply < ../edits.json
git diff --check
aos test-plan
```

The terminal locks the originals and stages every replacement before publishing. A conflict triggers a reverse pass that restores earlier files only while both versions still match. Each file switches atomically. Another process can observe a partially published set. After an interruption or incomplete rollback, inspect both the named file and the indicated `.aos-edit-*` sibling before making another change. Preserve unrelated work and compare with Git.

Use a separate Git worktree when tasks need independent checkouts. `aos worktree NAME` creates a sibling checkout. `aos pr` inspects GitHub’s current PR for the local revision with the signed-in GitHub CLI.

## Compare command plans against the same available resources

Send alternative `plan_commands` requests together when choosing a pool size or deciding whether two builds can run at once. The example compares two independent commands with the same commands in sequence. It runs neither.

```sh
aos batch <<'JSON'
{"calls":[
  {"tool":"host_resources"},
  {"tool":"plan_commands","arguments":{"steps":[
    {"id":"rust","argv":["cargo","test","--locked"],"memory_mib":768},
    {"id":"web","argv":["npm","test"],"memory_mib":768}
  ]}},
  {"tool":"plan_commands","arguments":{"parallelism":1,"steps":[
    {"id":"rust","argv":["cargo","test","--locked"],"memory_mib":768},
    {"id":"web","argv":["npm","test"],"memory_mib":768}
  ]}}
]}
JSON
```

Read `results[].result.budget` and `waves` on successful plans. A rejected alternative keeps its own error. The local budget matches `host_resources.local` and `workspace_capabilities.local` in the same batch. The worker can have a separate limit. A new request samples again. A preview reserves nothing, and live execution checks capacity independently.

## Run independent commands and verify the result

Check `aos resources` for current headroom and `aos storage [DIRECTORY [AREA]]` for space occupied by outputs such as `target`, `node_modules`, `.venv` and `.git`. Storage inspection only counts files under the named folder's direct output directories. It skips symbolic links, counts hard links once per request and returns no inner filenames. A request can stop at 32,768 entries, 24 levels or about 250 ms. If `partial` is set, inspect one area at a time. Reflinks, compression and snapshots affect how much space can actually be recovered. The tool never deletes files.

Use `plan_commands` or `aos plan < ../plan.json` for a dry run. The forecast shows dependency waves under the planner's current resource limits. A preview never starts a subprocess. Send the reviewed input to `aos run` from the terminal to execute it.

```sh
aos run <<'JSON'
{"parallelism":2,"timeout_ms":180000,"steps":[
  {"id":"changes","argv":["git","status","--short"]},
  {"id":"whitespace","argv":["git","diff","--check"]},
  {"id":"build","argv":["cargo","check","--locked"],"after":["whitespace"],"timeout_ms":150000}
]}
JSON
```

The plan accepts 1–24 steps. Give each a unique ID and an argument array. Dependencies must point to earlier IDs. A failed prerequisite skips its dependants. Independent tasks may finish. Parallelism defaults to two, with a ceiling of eight. Each independent step normally reserves a CPU and 128 MiB. A smaller host can still run one unestimated step. The scheduler checks local CPU quota, affinity, available memory, task slots and pressure. It revisits headroom as steps finish. The default deadlines are 30 seconds per step and two minutes per plan, each configurable up to 20 minutes. Output keeps a bounded beginning and end. Arguments receive no implicit shell expansion. These commands have normal user access and can change files. A timeout cannot undo a write.

Optional reservations make plans more precise.

- Use `threads` for CPU-heavy steps. It also suggests the job count to common toolchains, preserving smaller numeric environment limits.
- Use `cpu_millicores` from 1 to 1,000 only for single-threaded steps that spend time waiting. Two steps at 100 millicores each fit a 250-millicore budget if there is enough memory.
- Set `memory_mib` from a measured peak with margin. These values guide admission. Child processes can exceed them, and kernel limits still apply.
- Give steps that share a writable directory the same `exclusive` label. A label applies within one plan. Use separate worktrees to isolate independent agents.

To check whether CI can accept a verified checkout, send `{"preflight":true}` to `ci_plan`. A `ready` response includes the input fingerprint and manifest digest. Retry temporary pressure with a bounded delay, and [handle other refusals](ci.md#check-a-checkout-before-submitting) before queuing work. If the submission loses its reply, look for the accepted job before trying again.

For long tests use the [durable queue](checks.md). A file hash protects one edit. The repository fingerprint from `aos fingerprint` protects a queued test. Check `aos evidence` against the final Git inputs.

## Inspect a browser or desktop

Use a fresh Firefox session for a test app already running inside the workspace. The following example expects a form on port 3000.

```sh
aos browser <<'JSON'
{"url":"http://127.0.0.1:3000/","steps":[
  {"wait":"form"},{"fill":"#name","text":"Ada"},{"click":"button[type=submit]"},
  {"assert":"output","text":"Saved"},{"snapshot":"main"},{"shot":"saved.png"}
]}
JSON
```

The temporary profile does not inherit desktop logins. Actions use CSS selectors. Keep private information out of captures and treat page text as untrusted. For a shared app, first use `aos desktop status`, then `aos desktop start` if needed. `aos desktop windows` lists window IDs. Use `aos desktop --help` for screenshots, focus, clicks, key chords, typing from stdin and application launch. Check the target after a focus change. A shared desktop may contain someone else’s work. Ending it closes every application there.

The Mac launcher’s **Open Desktop** connects over the private SSH tunnel. T3’s Devices panel requires a supported mobile simulator or emulator. The Linux desktop opens in a browser using the same private route as the console.
