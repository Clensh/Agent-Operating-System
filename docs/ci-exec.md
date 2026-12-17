# Run an existing test command through Agent OS

Use `aos ci exec` when a project already defines its own test command. Keep the arguments, coverage flags, working directory and selected test files. The test process takes over the same terminal. This works from a subdirectory or a disposable checkout, with or without a manifest.

```sh
aos ci exec --plan -- npm test
aos ci exec -- npm test
```

The first command estimates capacity without starting the program. It can succeed with a missing executable. Only the second command runs the tests. Each launch samples the current limits again.

On Linux the memory estimate combines host `MemAvailable` with visible cgroup headroom. On a Mac the CLI uses the [Mach VM counters](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/vm_statistics.h) and physical memory. It counts free pages plus the smaller of inactive pages and file-backed pages excluding speculative pages. [The kernel already includes speculative pages in the free count](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/host.c). It adds no swap or compressed memory. This is an estimate of potential headroom. Other processes can consume it and some cached pages may remain in use.

## Use the same entry point everywhere

| Task | Example |
| --- | --- |
| Focused Vitest check | `aos ci exec -- npm test -- tests/parser.test.ts` |
| Existing coverage job | `aos ci exec -- npm run test:ci` |
| Python | `aos ci exec -- python3 -m pytest -q` |
| Go | `aos ci exec -- go test ./...` |
| Rust | `aos ci exec -- cargo test --locked` |
| Local integration script | `aos ci exec -- ./scripts/test-integration` |

Each line illustrates a separate use. Run the command the project calls for once. Keep the project's test selection, authorization checks, network boundaries, deadlines and artifact collection. If a parent script already owns the full test process tree, wrap that entry point once. Wrap separate jobs individually. The CLI runs on the machine where you start it.

For future sessions, a team can put the following instruction in `AGENTS.md`.

> Run test commands through `aos ci exec --` with the existing arguments, including filters, coverage, integration options and shard identifiers. Retain the original environment, timeouts, handling of failures and evidence checks. Use `aos ci run` for an existing Agent OS pipeline. Avoid wrapping a process twice. If Agent OS cannot start a job, report the reason and resolve the prerequisite before running it.

## What changes during launch

Agent OS checks the host's CI role, maintenance state and available CPU, memory and task slots. It budgets one command through the same scheduler as a CI pipeline. If the first reservation cannot fit, no test starts. The CLI sets `AOS_THREADS` and [thread hints](test-execution.md) for compilers, runtimes and numerical libraries. A positive inherited `AOS_THREADS` limits the request. The caller retains its `CI` setting. A runner that ignores hints can still start more processes. Use cgroups or the host's job limits for enforcement.

The CLI then replaces itself with the executable. stdin, stdout, stderr, process ID, signal delivery and the test's exit status go directly to the caller. There is no new background service, command string evaluation, output capture or second test launch. Existing Git hooks, test artifacts and reporters stay under project control. An operating system can use a script's interpreter. Use trusted executable paths and a trusted PATH. Test code has the user's permissions and environment.

The caller handles retries, cancellation and time limits. No learning, test discovery, result caching, Git fingerprint or inventory check is implied. Use [a pipeline](ci.md) for several coordinated jobs, [verified reports](junit.md) or durable checks. Foreground commands do not register with the background queue and cannot hold a machine reboot.

## Tune the resources

All Agent OS options come before the first `--`. The command and its arguments follow it. The CLI never reads `.aos/ci.json` in this mode.

- `--plan` prints a JSON preview with the budget, thread count, memory reservation and any pool settings. It omits the command arguments. It makes no reservation for a future launch.
- `--native-bytes` exposes the [Linux SDK](native-bytes.md) to one command. Eligible direct Node invocations also get the adapter. Keep this option off for coverage, instrumentation and shared or mutable input.
- `--max-threads N` caps automatic sizing at a number from 1 to 64.
- `--memory-mib N` estimates memory for the first worker, coordinator and their temporary data. The scheduler accounts for additional workers separately.
- `--toolchain node24` selects the pinned Node 24 installation on a provisioned workstation. A portable command uses the runner's installed toolchain by default.
- `--worker-pool JSON` takes the same [fixed worker settings](worker-pools.md) as a manifest. Set `--memory-mib` too. Use a project environment variable or an explicit `@workers` argument. The pool owns the slots, with inner thread hints of one. Use the full pipeline for adaptive history.

For example, this project runs build and test phases sequentially. The project reads both environment variables. Use measured estimates for the actual runner.

```sh
pool='{"env":[{"name":"BUILD_WORKERS","max":2},{"name":"TEST_WORKERS","max":6}],"max":6,"worker_mib":256,"worker_tasks":24,"coordinator_tasks":12}'
aos ci exec --memory-mib 512 --worker-pool "$pool" -- npm run test:ci
```

For phases that run one after another, [size each phase's memory and task budget](worker-pools.md#when-phases-need-different-resources). Use the same pool settings with `--plan` to see exactly which counts the runner would receive.

Use positive integers for inherited worker limits. An empty variable is an invalid limit. Omit an unset override. With no `env` in a pool the executable must take a worker count argument.

```sh
aos ci exec --memory-mib 384 --worker-pool '{"max":4,"worker_mib":128}' -- \
  node --test --test-concurrency=@workers
```

## Accelerate byte calculations in a test

A direct command can opt in without a manifest. Check the preview first.

```sh
aos ci exec --plan --native-bytes -- node --test packets.test.mts
aos ci exec --native-bytes -- node --test packets.test.mts
```

With an installed Linux bundle the preview shows `native_bytes.sdk` and `native_bytes.node_preloads`. A value of `1` means the launcher would request a preload. [Inspect the counters](native-bytes.md#javascript-and-typescript) to verify which operations actually ran in the adapter. Direct `node` and `nodejs` are eligible. Package managers, shells and absolute paths keep their argument lists. The launcher leaves `NODE_OPTIONS` alone.

Only use the opt-in on trusted, uninstrumented tests over initialized, private byte buffers without concurrent writers. If the matching SDK is absent, Agent OS launches the original command. Other languages can explicitly use the bindings in `AOS_BYTES_SDK` or the [stream interface](json-assertions.md). Commands that rely on the SDK should check availability first.

## Use a signed Linux command in GitHub Actions

For an existing workflow, set up the CLI once per job and use the [step output](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands#setting-an-output-parameter) for its absolute path. Install the project's toolchain and dependencies as usual. Put the CLI path in an environment variable and quote it at the point of use.

```yaml
- uses: Clensh/Agent-Operating-System@v0.9.29
  id: aos
  with:
    setup-only: 'true'
- name: Project checks
  env:
    AOS: ${{ steps.aos.outputs.binary }}
  run: '"$AOS" ci exec -- npm run test:ci'
```

Pin the reviewed 40-character release commit in a production workflow. A full commit ref must match the signed release. Setup always downloads and verifies a fresh matching Linux x86-64 or ARM64 command and its adapters. It leaves PATH alone. Omit `binary` and `base` in this mode. The executable lives under the [runner's temporary directory](https://docs.github.com/en/actions/reference/workflows-and-actions/contexts#runner-context) for the job. Keep untrusted code on disposable runners without sensitive credentials. See the [verification and runner requirements](ci.md#github-actions).

## Install outside GitHub Actions

Use a trusted checkout of the desired **released** Agent OS tag, with a matching signing key list. On Linux x86-64 or ARM64, Python 3.12+, curl and OpenSSH are required. The installer refuses an existing destination, including a symlink. A failed verification produces no executable path.

```sh
AOS=$(python3 -IB scripts/runner_setup.py "$HOME/agent-os-0.9.29" --commit "$(git rev-parse HEAD)") &&
  "$AOS" --version && printf '%s\n' "$AOS"
```

Retain the printed path for the rest of the session or add its parent to the runner's PATH. Keep the sibling SDK directory. To upgrade, use the next reviewed release and a new destination. Switch jobs only after verifying the new command.

On a Mac with the Rust toolchain installed, build the local command from the reviewed checkout with `cargo build --locked --release --bin aos`. Use the absolute path to `target/release/aos`. The Mac menu's `agent-os ci` command submits work to a configured VPS. The local `aos ci exec` command keeps the test on the current machine.
