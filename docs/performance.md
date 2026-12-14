# How fast is Agent OS compared with ordinary Linux commands?

Agent OS 0.4.1 runs on Ubuntu 24.04 LTS. The practical speedup comes from reusing work between tool calls. On this VPS, **20 sequential filename lookups including startup were 3.6× faster on 10,000 files and 2.8× faster on 100,000 files** than running Git for each lookup. For a single lookup Git won. For a static checkout a client that kept a simple dictionary of filenames won over the full sequence.

## Time from a fresh start

Each series starts from scratch and looks up 20 distinct basenames in order. The table shows the cumulative median in milliseconds over 30 series. Lower is faster.

| Files | Lookups completed | Git per lookup | Cached Git list | Agent OS session |
| ---: | ---: | ---: | ---: | ---: |
| 10,000 | 1 | 5.47 | 14.03 | 22.32 |
| 10,000 | 5 | 26.41 | 14.05 | 23.66 |
| 10,000 | 10 | 47.78 | 14.05 | 24.58 |
| 10,000 | 20 | 94.37 | 14.06 | 26.28 |
| 100,000 | 1 | 24.84 | 111.84 | 145.55 |
| 100,000 | 5 | 124.06 | 111.86 | 146.98 |
| 100,000 | 10 | 227.35 | 111.86 | 148.78 |
| 100,000 | 20 | 436.34 | 111.88 | 153.90 |

- **Git per lookup** starts `git ls-files -- "*/NAME"` for each basename. The harness reads and checks each answer.
- **Cached Git list** runs `git ls-files -z` once and builds a Python dictionary of basenames to paths. It includes that setup cost. It assumes the checkout stays unchanged and has no invalidation or untracked file discovery.
- **Agent OS session** starts `aos mcp`, negotiates the protocol, reads the tool list and calls `find_files` for each basename. It builds a filtered inventory including untracked files and installs Linux watches where possible. Its search also supports partial names and ranking.

The Agent OS median first beat per-call Git on lookup 5 in the smaller tree and lookup 7 in the larger one. All requests were back to back, with no edits or pauses. New paths, Git metadata changes and expiry can trigger a rebuild. A watched inventory expires after 30 seconds at most. Without complete watches the limit is 3 seconds. Spreading requests over long model turns can reduce or erase the benefit.

## Individual operations

Each cell gives the median / p95 in milliseconds. **Direct** starts the usual command. **Fresh** starts a separate `aos` process. **Connected** sends a request to an already running MCP server. The first map and one warmup of each command are excluded here. The C build uses the CLI runner only.

| Files | Operation | Direct | Fresh | Connected |
| ---: | --- | ---: | ---: | ---: |
| 10,000 | Read the file count | 8.20 / 9.56 | 23.44 / 31.77 | 0.306 / 0.401 |
| 10,000 | Find one exact basename | 5.97 / 7.71 | 22.66 / 29.49 | 0.396 / 0.552 |
| 10,000 | Report a clean Git tree | 29.32 / 41.34 | 29.80 / 39.33 | 28.71 / 41.70 |
| 10,000 | Locate four identifiers | 48.28 / 67.86 | 64.56 / 91.88 | 47.81 / 75.23 |
| 10,000 | Compile one C file | 65.28 / 90.09 | 68.38 / 85.62 | — |
| 100,000 | Read the file count | 36.08 / 49.83 | 143.19 / 167.43 | 0.264 / 0.398 |
| 100,000 | Find one exact basename | 24.88 / 30.54 | 144.92 / 181.89 | 0.756 / 1.14 |
| 100,000 | Report a clean Git tree | 182.40 / 216.64 | 176.11 / 219.87 | 175.82 / 251.30 |
| 100,000 | Locate four identifiers | 398.14 / 646.16 | 822.90 / 1494.21 | 480.29 / 786.76 |
| 100,000 | Compile one C file | 55.36 / 78.73 | 55.36 / 89.85 | — |

A connected filename lookup was about **15×** and **33×** faster respectively than a new Git process. A count is especially cheap because it reads the existing map while Git prints every tracked path. Git status and compilation showed little consistent difference. On 100,000 files one ripgrep query finished about 82 ms sooner than the connected trace. Agent OS also reports hashes and groups locations by symbol.

The first row for each task compares matching answers on these clean fixtures. Git and the agent tools can return different sets of files on a real checkout. In particular, Agent OS filters private paths and may include untracked files.

## Reproduce

Run from the repository as a workspace user with space for a disposable tree. The scripts use the Python standard library. The second command creates 100,000 files and can take several minutes.

```sh
mkdir -p "$HOME/.cache"
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 10000 --trials 30 --sessions
TMPDIR="$HOME/.cache" python3 -IB scripts/compare-linux --binary /usr/local/bin/aos --paths 100000 --trials 30 --sessions
```

Measured on 14 December 2026 on a shared two-vCPU x86-64 VPS with 3.7 GiB of RAM and a compressed Btrfs workspace. The release build ran with Git 2.43.0, ripgrep 14.1.0 and GCC 13.3.0. The harness rotates the order of the alternatives, verifies the answers, times local wall-clock latency and uses nearest-rank p95. The filesystem page cache stays warm. The session measurements include setup through receipt of each answer and exclude teardown.

The [fixture](../scripts/qa/bench.py) puts 1,000 tiny Rust files per package on disk and commits them locally. Four unique identifiers occur in the final file. The [comparison](../scripts/compare-linux) counts NUL-delimited paths, finds that last filename, checks a clean porcelain status and compares a single fixed-string whole-word ripgrep invocation with a four-symbol trace across all result pages. Both build variants compile the same 32-function C file to the null device with `cc -O2 -c`. [Session timing](../scripts/qa/navigation.py) samples distinct files spread across the tree.

These measurements cover local tools on one Linux installation. They cannot establish a kernel speedup, whole-project build speed, code quality, remote desktop responsiveness or the time a hosted model takes to complete a task.
