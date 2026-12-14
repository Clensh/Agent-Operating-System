# How fast is Agent OS compared with ordinary Linux commands?

Agent OS 0.4.2 runs on Ubuntu 24.04 LTS. The practical speedup comes from reusing work between tool calls. On this VPS, **20 sequential filename lookups including startup were 4.4× faster on the Agent OS source tree, 3.9× on 10,000 files and 2.4× on 100,000 files** than running Git for each lookup. Git won the first lookup. For an unchanged checkout, a simple cached dictionary won over the full sequence.

## Time from a fresh start

Each series starts from scratch and looks up 20 distinct basenames in order. The table shows the cumulative median for the entire sequence in milliseconds over 30 series. Lower is faster. The last column gives the first lookup where the Agent OS median beat separate Git commands.

| Files | Git per lookup | Cached Git list | Agent OS session | Speedup vs separate commands | First win |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 248 | 39.63 | 2.43 | 8.93 | 4.4× | 4 |
| 10,000 | 94.62 | 12.73 | 24.52 | 3.9× | 5 |
| 100,000 | 503.16 | 125.33 | 205.52 | 2.4× | 8 |

- **Git per lookup** starts `git ls-files -- "*/NAME"` for each basename. The harness reads and checks each answer.
- **Cached Git list** runs `git ls-files -z` once and builds a Python dictionary of basenames to paths. It includes that setup cost. It assumes the checkout stays unchanged and has no invalidation or untracked file discovery.
- **Agent OS session** starts `aos mcp`, negotiates the protocol, reads the tool list and calls `find_files` for each basename. It builds a filtered inventory including untracked files and installs Linux watches where possible. Its search also supports partial names and ranking.

The small checkout was a fresh Git import of this repository’s 248 files at [v0.4.1](https://github.com/Clensh/Agent-Operating-System/tree/v0.4.1). Its queries sampled 20 unique Rust filenames spread through `src/`. The two larger workspaces used generated files. All requests were back to back with no edits or pauses. New paths, Git metadata changes and expiry can trigger a rebuild. A watched inventory expires after 30 seconds at most. Without complete watches the limit is 3 seconds. Spreading requests over long model turns can reduce or erase the benefit.

Host load affected first-look timings. In a separate 30-pair check on the same 100,000-file checkout, the 0.4.2 build returned the first name sooner in 15 pairs and later in 15. It completed all 20 requests sooner in 17 pairs. The median full-session times were 182 ms on 0.4.1 and 196 ms on 0.4.2. There was no consistent startup win.

## Individual operations

Each cell gives the median / p95 in milliseconds. **Direct** starts the usual command. **Fresh** starts a separate `aos` process. **Connected** sends a request to an already running MCP server. The first map and one warmup of each command are excluded here. The C build uses the CLI runner only.

| Files | Operation | Direct | Fresh | Connected |
| ---: | --- | ---: | ---: | ---: |
| 10,000 | Read the file count | 9.12 / 11.35 | 25.59 / 32.83 | 0.386 / 0.528 |
| 10,000 | Find one exact basename | 6.51 / 9.11 | 24.07 / 29.24 | 0.458 / 0.746 |
| 10,000 | Report a clean Git tree | 84.81 / 110.67 | 79.45 / 111.65 | 79.60 / 98.28 |
| 10,000 | Locate four identifiers | 60.30 / 75.69 | 76.37 / 114.43 | 58.50 / 87.13 |
| 10,000 | Compile one C file | 78.85 / 90.19 | 81.78 / 95.34 | — |
| 100,000 | Read the file count | 41.33 / 56.83 | 152.33 / 204.81 | 0.280 / 0.395 |
| 100,000 | Find one exact basename | 28.89 / 42.42 | 187.49 / 222.18 | 0.753 / 1.10 |
| 100,000 | Report a clean Git tree | 178.11 / 252.72 | 182.18 / 269.09 | 182.79 / 261.88 |
| 100,000 | Locate four identifiers | 421.84 / 559.84 | 801.92 / 1051.65 | 490.54 / 747.73 |
| 100,000 | Compile one C file | 57.96 / 84.04 | 60.52 / 87.84 | — |

Connected filename lookups were about **14×** and **38×** faster respectively than a new Git process. A count is especially cheap because it reads the existing map while Git prints every tracked path. Git status was close in both directions. The small C compile took about 4% longer through the runner. A single ripgrep command took 422 ms to scan 100,000 files for four symbols versus 491 ms for an agent trace. Agent OS traces also report hashes and group locations by symbol.

The harness verifies matching answers on these clean fixtures. Git and the agent tools can return different sets of files on a real checkout. In particular, Agent OS filters private paths and may include untracked files.

## Guarded edits across releases

This comparison is between two Agent OS builds on the same host. Each cell gives median milliseconds for 0.4.1 → 0.4.2. The speedup compares whole cycles. A median total can differ from the sum of the individual medians.

| Files | Read | Apply edit | Next lookup | Whole cycle | Speedup |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 10,000 | 21.52 → 6.31 | 35.48 → 21.88 | 21.70 → 0.428 | 76.54 → 28.63 | 2.7× |
| 100,000 | 173.91 → 20.75 | 192.75 → 36.29 | 197.17 → 1.10 | 561.26 → 60.84 | 9.2× |

A trial runs `aos read` and `aos edit --apply` as fresh commands, then looks up the file on a connected session. After timing, it reopens the file through the session and compares the SHA-256 and exact lines with the expected edit. The script alternates which build runs first, discards one warmup and measures 30 cycles per build. Each starts with a warm path inventory. The file is tiny. Larger file writes and slower disks can dominate this operation.

Single-file reads, outlines and guarded edits now ask Git about the literal path. The Linux watcher keeps its path list across a complete guarded exchange when it can confirm the destination still exists as an ordinary file. Changes to ignore rules, unexpected events and ambiguous moves force a refresh. Each edit still checks the original digest, uses an atomic exchange and syncs data to disk.

## Reproduce

Run from the repository as a workspace user with space for a disposable tree. The scripts use the Python standard library. The second command creates 100,000 files and can take several minutes.

```sh
mkdir -p "$HOME/.cache"
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 10000 --trials 30 --sessions
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 100000 --trials 30 --sessions
TMPDIR="$HOME/.cache" python3 -IB scripts/benchmark --binary /usr/local/bin/aos --paths 100000 --guarded-edits 30
```

Include `--baseline /path/to/older/aos` on the last command to compare against an older build with guarded edits. Keep the two binaries available throughout the run.

Measured on 14 December 2026 on a shared two-vCPU x86-64 VPS with 3.7 GiB of RAM and a compressed Btrfs workspace. The release build ran with Git 2.43.0, ripgrep 14.1.0 and GCC 13.3.0. The harness rotates the order of the alternatives, verifies the answers, times local wall-clock latency and uses nearest-rank p95. The filesystem page cache stays warm. The session measurements include setup through receipt of each answer and exclude teardown.

The [fixture](../scripts/qa/bench.py) puts 1,000 tiny Rust files per package on disk and commits them locally. Four unique identifiers occur in the final file. The [comparison](../scripts/compare-linux) counts NUL-delimited paths, finds that last filename, checks a clean porcelain status and compares a single fixed-string whole-word ripgrep invocation with a four-symbol trace across all result pages. Both build variants compile the same 32-function C file to the null device with `cc -O2 -c`. [Session timing](../scripts/qa/navigation.py) samples distinct files spread across the tree. The [edit benchmark](../scripts/qa/edit_bench.py) changes one literal in the first file.

These measurements cover local tools on one Linux installation. They cannot establish a kernel speedup, whole-project build speed, code quality, remote desktop responsiveness or the time a hosted model takes to complete a task.
