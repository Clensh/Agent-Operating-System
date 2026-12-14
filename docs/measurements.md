# Validation notes for 0.1

Measured on 14 December 2026 on a small VPS shared with existing applications. These are engineering measurements for a particular build. They do not predict model latency, hosted token throughput or performance on another machine.

## Project tools

The candidates used the native x86-64 Rust release binaries, a 2-vCPU VPS with about 3.7 GiB of RAM, a 38 GiB host disk and a compressed 12 GiB Btrfs workspace. The test invoked the installed Git executable and one long-lived `aos mcp` process per fixture, accounting for the stdio and JSON round trip. Each warm measurement used 40 requests. The p95 is the nearest-rank 38th sorted sample. Time is in milliseconds.

| Fixture | First map | Warm map p50 / p95 | Exact filename p50 / p95 | Broad path query p50 / p95 |
| --- | ---: | ---: | ---: | ---: |
| `7b00d72` with 100,000 synthetic Git index paths | 125.280 | 0.127 / 0.230 | 0.592 / 0.794 | 5.245 / 6.351 |
| `7b00d72` with 100,000 files on disk | 159.768 | 0.126 / 0.208 | 0.667 / 1.265 | 3.285 / 5.667 |
| `d627eed` with 100,000 files and Linux watches during a rebuild | 190.052 | 0.160 / 0.236 | 0.386 / 0.448 | 5.683 / 7.871 |
| `9252b13` with 100,000 files and a unique final declaration | 221.733 | 0.087 / 0.201 | 0.561 / 0.669 | 3.340 / 6.049 |

The first disk-backed run returned the first 25 text matches in 0.500 ms at p50 and 1.123 ms at p95. The watch-enabled build took 0.942 ms at p50 and 1.268 ms at p95 for the same query. Because the second run overlapped a Cargo rebuild, these runs cannot isolate the cost of the watcher. Every file contains the same short matching line. This measures early results. Rare or absent text may require many more reads. The search stops at a time or byte budget and reports incomplete results. The first map includes inventory creation in a fresh process. The host page cache was left intact and no unrelated VM work was stopped.

The `9252b13` run measured the first 25 text matches at 0.706 ms p50 and 1.203 ms p95. A separate query looked for one whole identifier in the very last file. With the 1,000-file package specified, this took 13.318 ms p50 and 23.348 ms p95. An unrestricted scan reached it in 1,067.584 ms across four requests, counting all 100,000 files and zero skips. This single full scan illustrates the cost of checking every file. An empty page with a `next` token still has work left.

Reproduce with a normal workspace user, Git, Python and enough space for disposable files. Fixture creation and cleanup are outside the timed queries.

```sh
TMPDIR="$HOME/.cache" python3 scripts/benchmark --binary /usr/local/bin/aos --paths 100000
TMPDIR="$HOME/.cache" python3 scripts/benchmark --binary /usr/local/bin/aos --paths 100000 --materialize
python3 scripts/check-codex /usr/local/bin/aos
```

An independent run against the Codex app server discovered eleven tools, mapped a one-file temporary repository, found a specific declaration and continued a scoped reference search to the next line. The test runs with an isolated home, ephemeral read-only thread and no hosted turn. Both the handshake and tool-list tests cover the [MCP 2026-07-28 discovery schema](https://modelcontextprotocol.io/specification/2026-07-28/schema) and older initialization requests. Claude Code was registered separately. Its project trust prompt remains the operator's decision.

## Queue and desktop

A real queue test exposed a delay of several seconds when a worker socket had just been registered. The fix waits for writability before sending the hint and retains the periodic recovery scan. With the fix on the VPS, eight map submissions against the Agent OS checkout took 13.85–18.26 ms from local HTTP submission through observing completion. Three warm Rust test jobs took 779–865 ms. The queue includes process startup, Git and SQLite writes. It is separate from cached in-process tool time.

A later native run of the expanded suite required about 26.5 seconds to rebuild changed dependencies and 748 ms for the next warm check. A full initial build took roughly 136 seconds with a single compiler slot. Keep cold build time separate from test execution.

With the desktop stopped, the agent service group used about 222 MiB of anonymous memory in one post-boot sample, plus reclaimable file cache and kernel memory. A desktop session ran Xfce, a terminal and Firefox. Disconnecting and reconnecting preserved the terminal. The test confirmed the workspace could run Git, Cargo and `aos`. The host reported no cgroup OOM kills during these checks.

## Deployment and failure cases

- Invalid signatures, replayed sequences, changed release contents, unsafe archives, interrupted writes, stale file hashes and duplicate or cancelled jobs have fast offline regression tests.
- A deliberately unhealthy test release in staging restored the previous console and left its worker and T3 processes running. A pending job prevented disruptive work. New job and pairing requests were rejected during a native drain.
- A signed reboot-required candidate went through the normal maintenance timer on the actual VPS. Its boot ID changed and `agent-os.target` reached active state 9.928 seconds into userspace. Systemd measured 14.999 seconds for total startup. These figures exclude the provider's virtual hardware reset and SSH reconnect.
- After boot, the workspace, pseudoterminals, cgroups, private networking, Mac launcher, T3 and queue were available. All four prior containers retained their identities, the database health check passed and nginx and SSH were active. The desktop remained off. A subsequent worker update kept the T3 process running.
- Cutting the SSH connection during a desktop session left its process running. The browser retained its last readings and timestamp through repeated navigation and restored live monitoring and desktop access after reconnection.
- A read-only checkpoint on the native Btrfs volume recovered an uncommitted test file byte for byte after its live copy was removed. The test rejected duplicate names, links and parent traversal and verified that the workspace user could not read the snapshot directly.

## Limits

Queries use a bounded, short-lived path inventory. The CLI starts a new process per invocation. MCP and web clients reuse the index. On Linux, structural events invalidate it between calls. At most 1,024 subdirectories are watched. The inventory is refreshed after 30 seconds, or three seconds when monitoring is unavailable. Files added to a previously empty, unwatched directory may need an explicit refresh. Use `refresh: true` after structural changes. Content reads reopen files without following symlinks. Declaration and candidate-test matching are heuristics. Neither speed measurements nor successful recovery checks establish universal performance or security guarantees.
