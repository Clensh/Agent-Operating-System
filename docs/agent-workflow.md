# Use Agent OS in a real checkout

Run these commands in the Agent OS terminal under the workstation account. For queued checks, use a Git working tree directly under `~/Projects`. Inspect unfamiliar code before running builds or a language server.

## Discover the available tools

```sh
aos guide
aos capabilities
aos resources
aos update status
```

Codex and Claude Code use the same local `aos mcp` server. Its 18 tools are read-only. The installed command inventory and current project markers are available through `workspace_capabilities`. Check `host_resources` before parallel builds. Terminal actions run as the workstation user, subject to the harness’s normal permissions. A new session gets shared operating instructions if its global instructions file is absent. Existing instructions remain untouched.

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

The same JSON works with the MCP `batch` tool. Up to 16 reads share one inventory. Identical calls reuse their result. Check each result in input order for errors and continuation tokens. Files can change between reads. For multiple identifiers, prefer `aos trace first,second` to scan the text once.

Keep the MCP connection open when navigating a project. For a known file at the terminal, `aos read PATH` returns the first page with its SHA-256. A single read, outline or guarded edit asks Git about just that literal path. `aos context PATH` builds an inventory to find related files and likely tests. Use `aos outline PATH` for declarations and `aos read PATH LINE SHA256` for the next page of the original text. The outline labels the parser used. A lexical match can be a comment or string. Continue a large outline with `aos outline PATH OFFSET SHA256`.

For semantic results, run `aos inspect PATH LINE COLUMN SHA256` on a symbol in a trusted checkout. Lines and UTF-16 columns start at 1. This starts one language server on demand for Rust, Python, C, C++, Go, JavaScript, TypeScript or Swift. It returns project-local locations and hover text where available, checks the file hash again and stops the server. Check `reference_scope` before editing. A server with a cold index, particularly SourceKit, may only return highlights in this file. Those results say `file` and `partial: true`. An empty result says `unavailable`. Even a `workspace` result can miss references during indexing. Cross-check with `aos refs NAME` and run the relevant tests.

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

Review the preview before applying. On Linux the file watcher can reuse its path list across a completed guarded replacement. Reads still reopen the file. Changes to ignore rules or Git metadata, ordinary moves and incomplete event sequences invalidate the list. Ambiguous, overlapping, stale or unsafe replacements fail. On a conflict, reread the file and inspect any recovery path in the error. This operation only changes one file. Use a separate Git worktree when tasks need independent checkouts. `aos worktree NAME` creates a sibling checkout. `aos pr` inspects GitHub’s current PR for the local revision with the signed-in GitHub CLI.

## Run independent commands and verify the result

```sh
aos run <<'JSON'
{"parallelism":2,"timeout_ms":180000,"steps":[
  {"id":"changes","argv":["git","status","--short"]},
  {"id":"whitespace","argv":["git","diff","--check"]},
  {"id":"build","argv":["cargo","check","--locked"],"after":["whitespace"],"timeout_ms":150000}
]}
JSON
```

The plan accepts 1–24 steps. Give each a unique ID and an argument array. Dependencies must point to earlier IDs. A failed prerequisite skips its dependants. Independent tasks may finish. Parallelism defaults to two and is limited to eight and the available CPUs. The default deadlines are 30 seconds per step and two minutes per plan, each configurable up to 20 minutes. Output keeps a bounded beginning and end. Arguments receive no implicit shell expansion. These commands have normal user access and can change files. A timeout cannot undo a write.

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
