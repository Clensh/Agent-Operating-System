# How fast is Agent OS compared with ordinary Linux commands?

Agent OS 0.5.0 runs on Ubuntu 24.04 LTS. The largest gains on this two-vCPU VPS came from sharing file reads and reusing a live project inventory. A fresh Git command can still be faster for a single question. These timings cover local tools and exclude model latency. Both builds use the same Linux kernel.

## Changes since 0.4.3

On 100,000 files, four related search requests took **322 ms** in one batch, down from **1,112 ms**. Reading eight known files took **61 ms**, down from **177 ms**. The newer release won all 30 pairs in both cases. One four-name trace already shared a pass in 0.4.3. It improved less and occasionally regressed.

Each duration gives median / p95 in milliseconds. Speedup divides the earlier median by the new median. Wins count paired trials where 0.5.0 finished first.

| Files | Operation | 0.4.3 | 0.5.0 | Speedup | Wins |
| ---: | --- | ---: | ---: | ---: | ---: |
| 10,000 | Fresh project map | 20.87 / 27.57 | 18.73 / 23.30 | 1.11× | 22/30 |
| 10,000 | Eight known excerpts | 22.66 / 29.97 | 14.27 / 19.61 | 1.59× | 30/30 |
| 10,000 | One four-name trace | 68.65 / 96.19 | 65.56 / 74.17 | 1.05× | 23/30 |
| 10,000 | Four search requests | 207.05 / 267.70 | 58.03 / 95.96 | 3.57× | 30/30 |
| 100,000 | Fresh project map | 206.46 / 251.87 | 163.53 / 205.00 | 1.26× | 30/30 |
| 100,000 | Eight known excerpts | 176.83 / 195.08 | 60.91 / 77.49 | 2.90× | 30/30 |
| 100,000 | One four-name trace | 503.36 / 741.81 | 465.47 / 603.30 | 1.08× | 23/30 |
| 100,000 | Four search requests | 1112.42 / 1504.86 | 321.64 / 474.41 | 3.46× | 30/30 |

The [comparison harness](../scripts/compare-builds) rotates which release goes first on the same Btrfs tree, excludes a warmup per case and checks answers before accepting any timing. There were no failed comparisons. The [480 individual timings](benchmarks/0.5.0.json) include binary digests, trial order and sample standard deviations. Host contention can affect both versions. The foreground service allowed two CPUs, 768 MiB, 128 tasks and no swap.

- **Fresh commands** include CLI startup. A map reads a generated Git index and counts all visible files. One `aos batch` reads eight exact paths spread across the tree. Each returned digest must match the source file. In 0.5.0 Git checks those names together without building a complete map.
- **Open connections** use an MCP process per release. The trace and the batch each locate four names in the last file. The batch includes two text searches, a symbol search and a reference search. The benchmark follows every continuation, requires full coverage and checks locations and hashes. Compatible searches share reads in 0.5.0. The first map is outside these timings. An inventory that expires during measurement has to be rebuilt.

To repeat, use the signed Linux binaries from [v0.4.3](https://github.com/Clensh/Agent-Operating-System/releases/tag/v0.4.3) and [v0.5.0](https://github.com/Clensh/Agent-Operating-System/releases/tag/v0.5.0). Point `OLD` and `NEW` at each verified `bin/aos`. Run in this repository as an unprivileged user with space for a disposable tree.

```sh
export TMPDIR="$HOME/.cache"
mkdir -p "$TMPDIR"
python3 -IB scripts/compare-builds --samples --trials 30 --paths 10000 "$OLD" "$NEW"
python3 -IB scripts/compare-builds --samples --trials 30 --paths 100000 "$OLD" "$NEW"
```

See the [workload checks](measurements.md#agent-tools-and-workload-limits-in-050) for real CPU, memory and process ceilings.

## Agent OS 0.5.0 and ordinary Linux tools

### From the first lookup to the twentieth

We started each method from scratch, looked up 20 distinct filenames in sequence and verified every returned path. Each cell gives a cumulative median in milliseconds across 30 trials. The speedup compares one MCP session to a separate Git process for each name. The last column identifies the first lookup where the cumulative MCP median was lower.

| Files | Git ×1 | MCP ×1 | Git ×20 | Cached list ×20 | MCP ×20 | Speedup at 20 | First win |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Agent OS (288) | 2.14 | 6.01 | 35.90 | 2.25 | 8.55 | 4.20× | 4 |
| 10,000 | 5.64 | 21.45 | 93.58 | 12.12 | 24.60 | 3.80× | 5 |
| 100,000 | 29.65 | 180.22 | 558.30 | 137.48 | 188.80 | 2.96× | 7 |

The small tree was a fresh Git import of [these Agent OS sources](https://github.com/Clensh/Agent-Operating-System/tree/d0d7991976bb692638fb14d2c6235420ba8fd108). The other two used generated projects. The [comparison script](../scripts/compare-linux) accepts `--source /path/to/clean/checkout` to repeat the real-source session test. For generated projects use the [reproduction commands](#reproduce) below.

A single Git command won the first lookup everywhere. The in-memory dictionary built from `git ls-files -z` won the full static sequence on all three trees. It does not update during a session. The MCP session includes protocol setup, tool discovery, path filtering and Linux file watches. The sequence has no edits or pauses. Expiry and path changes can force a rebuild, so a long gap between questions can erase the benefit.

### Individual operations

The direct commands are Git, one ripgrep invocation for four identifiers and `cc -O2 -c`. Fresh starts a CLI process. Connected uses an existing MCP process after one map. Each cell gives median / p95 milliseconds over 30 trials after warmup. Each alternative must return the expected result.

| Files | Operation | Direct | Fresh | Connected |
| ---: | --- | ---: | ---: | ---: |
| 10,000 | File count | 7.19 / 9.99 | 21.02 / 25.33 | 0.301 / 0.440 |
| 10,000 | One basename | 5.70 / 6.90 | 20.70 / 25.03 | 0.367 / 0.462 |
| 10,000 | Clean status | 27.75 / 35.12 | 29.92 / 38.11 | 27.38 / 35.52 |
| 10,000 | Four identifiers | 47.02 / 78.74 | 51.41 / 94.03 | 34.17 / 67.14 |
| 10,000 | C compilation | 57.59 / 98.04 | 82.75 / 99.64 | — |
| 100,000 | File count | 40.50 / 57.57 | 144.42 / 204.92 | 0.272 / 0.487 |
| 100,000 | One basename | 26.36 / 28.67 | 132.25 / 156.93 | 0.720 / 1.04 |
| 100,000 | Clean status | 186.92 / 235.86 | 189.08 / 248.88 | 173.89 / 224.41 |
| 100,000 | Four identifiers | 351.51 / 558.62 | 587.11 / 810.11 | 331.38 / 572.50 |
| 100,000 | C compilation | 71.30 / 93.06 | 63.76 / 96.17 | — |

A warm file count reuses the map, while Git prints the tracked paths. Agent OS also admits visible untracked paths and filters private names. The sets can differ outside the fixture. The fresh CLI takes extra time to assemble this information. The connected trace also returns hashes, sample lines and test leads. Its 100,000-file median beat a single ripgrep command, while its p95 was higher. Git status used Git in every case. The same compiler ran on both sides. Compilation results varied in both directions, so there is no consistent evidence for faster builds.

### Idle resources

After mapping and searching 100,000 indexed names, both MCP processes remained connected without input for 32 seconds. The 0.4.3 process kept its watches and 12,144 KiB of anonymous resident memory. The 0.5.0 process released its watches and fell from 12,164 to 380 KiB of anonymous memory. Total resident memory on that process fell from 14,260 to 2,476 KiB. Both processes subsequently found and read a newly added file. This fixture materialized directories and the Git index only.

A separate 17-second check ran two private console instances without a viewer. The read system call counter rose by 1,094 in 0.4.3 and 272 in 0.5.0. Both returned 19 history points after reconnect. The newer console returned a current status sample. The counters describe one observation. They do not measure bytes transferred or CPU time. Reproduce with the [idle probe](../scripts/check-idle).

```sh
python3 -IB scripts/check-idle "$OLD" "$NEW"
python3 -IB scripts/check-idle --console "$OLD" "$NEW"
```

## Earlier measurements with 0.4.2

Agent OS 0.4.2 runs on Ubuntu 24.04 LTS. The practical speedup comes from reusing work between tool calls. On this VPS, **20 sequential filename lookups including startup were 4.4× faster on the Agent OS source tree, 3.9× on 10,000 files and 2.4× on 100,000 files** than running Git for each lookup. Git won the first lookup. For an unchanged checkout, a simple cached dictionary won over the full sequence.

### Time from a fresh start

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

### Earlier individual operations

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

### Guarded edits across releases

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
