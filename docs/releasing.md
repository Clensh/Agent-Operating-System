# Publish an Agent OS release

Agent OS follows the latest stable [GitHub release](https://github.com/Clensh/Agent-Operating-System/releases). A Git push alone does not publish an update. Workstation accounts have no release key or administrative deployment credential.

## Check providers and workspace tools

Run `python3 scripts/check-providers` on the build machine to compare the pins with upstream releases. Use Python 3.12 or newer. For a proposed change, run the following from the repository root.

```sh
mkdir -p .build
python3 scripts/check-providers --candidate .build/proposed-pins.json
diff -u os/providers.json .build/proposed-pins.json
python3 scripts/check-providers --tools --candidate .build/proposed-tools.json
diff -u os/runtime/tools.json .build/proposed-tools.json
# After reviewing new pins, construct the final manifests from verified archives.
python3 scripts/seal-tools .build/proposed-pins.json .build/proposed-tools.json --output .build/trees.json
diff -u os/runtime/trees.json .build/trees.json
```

The proposal and sealing commands refuse to overwrite existing files. Both reject downgrades and metadata changes to the same version. Review the publisher, platform, archive layout and executable paths independently. The provider pins cover T3 Code, Codex and Claude Code. The workspace pins cover GitHub CLI, Git LFS, uv, the desktop client, Node.js, TypeScript, pnpm, Yarn, esbuild, Swift and Zig.

* The candidate check authenticates new Swift and Zig archives with GPG and minisign. Verify the [Swift signing key](https://www.swift.org/keys/active/) and [Zig public key](https://ziglang.org/download/) independently before changing anchors.
* For Claude Code, the parent package must name the exact Linux x64 package. Sealing checks its npm SHA-512 digest, verifies [Anthropic’s signed manifest](https://code.claude.com/docs/en/setup#verify-the-manifest-signature) in a temporary GPG keyring and compares the extracted executable’s version, name, size and SHA-256 with that release. The pinned primary fingerprint is `31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE`. Offline sealing with `--cache DIR` uses `claude.tgz`, `release.asc`, `manifest.json` and `manifest.json.sig` in that directory. A missing signature blocks the proposal.
* The Node checker follows each approved LTS major separately and records its bundled npm version. The primary runtime owns the global npm and npx links. The Node 24 directory carries a private pair for commands selected with `aos with node24`. Verify [Node release checksums and signatures](https://github.com/nodejs/node#verifying-binaries) before accepting changes.

By default, sealing reopens every archive, hashes its normalized tree and computes space requirements. For a small update, add `--changed-only` to the sealing command **before editing any tracked pins**. It compares each proposal with the reviewed checkout. Only identical entries with valid integrity records reuse their previous tree hashes. The target still checks every installed tree before activation.

Review all three diffs. Copy approved provider, workspace and integrity records to `os/providers.json`, `os/runtime/tools.json` and `os/runtime/trees.json`, respectively. This separation keeps an integrity-only change from triggering a provider migration. Test the actual binaries and T3 profile migration against a disposable copy before signing. An upstream announcement alone never authorizes code execution on the host.

## Build and promote

1. Review the change, increment the package version and commit the updated lockfile. Use a fresh checkout of the exact reviewed commit. The assembler takes the runtime and web files from the Git tree and refuses uncommitted build inputs. Pick a sequence greater than every previously signed build on this channel, including private test builds.
2. Keep the Ed25519 signing identity outside the checkout and off the workstation. The installed public trust file is pinned before the first release. Key rotation is a separate operator action.
3. Build on Linux x86-64 with the Rust musl and GNU targets, musl development tools and the system C compiler. Use Zig when cross-compiling. For the ARM64 adapters also install an ARM64 GNU linker driver with its target libraries, such as `aarch64-linux-gnu-gcc` on Linux. Override the driver with `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER` if needed. Keep the [Cortex-A53 linker fix](https://reviews.llvm.org/D36742) enabled. The Node adapter needs the C headers for Node-API and Rust’s WebAssembly target. If the headers are outside the Node installation prefix, set `NODE_INCLUDE` to the directory containing `node_api.h`. The programs use musl. The optional JSON and record checks share one glibc library. Check all three native interfaces with `scripts/check-runners` on Linux. Use Python 3.12 or newer for assembly and packaging. Set `PYTHON` for the assembler if `python3` points to an older interpreter. Install `cargo-deny` on the signing machine. Packaging checks the locked dependency tree against RustSec and stops before signing if the audit fails. The offline test loop remains independent of this network check.

```sh
rustup target add x86_64-unknown-linux-musl x86_64-unknown-linux-gnu aarch64-unknown-linux-musl aarch64-unknown-linux-gnu wasm32-unknown-unknown
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
./scripts/test
./scripts/assemble --arm64-cli
python3 scripts/pack-release --sequence "$SEQUENCE" --output .build/stable
python3 -IB os/update/verify .build/stable
```

The assembler records the commit and fingerprints the complete host tree and optional ARM64 output. The signer checks those fingerprints again against a private copy before signing. If any target changed, reassemble and retest. For an x86-64-only build, omit `--arm64-cli`. The command index will then have only that architecture.

The signing script defaults to `~/.config/agent-os/release`. Add `--reboot` for changes that require a new boot. The timestamp and expiry are signed. The archive uses normalized owners, modes, ordering and modification times. Never reuse an output directory or sequence for different bytes.

4. Verify these exact assets on a separate machine with the pinned public key. Test installation, active work deferral, cancellation, recovery, T3 pairing, harness discovery, project searches, a real check, and the desktop lifecycle. Use synthetic work for failure injection. Test a host restart for a reboot-required build.
5. After checks pass, publish the four host files (`agent-os.signed`, `agent-os.json`, `agent-os.json.sig`, `agent-os-linux-x86_64.tar.gz`), the command index (`aos-cli.signed`) and its binaries (`aos-linux-x86_64.tar.gz` and, when built, `aos-linux-aarch64.tar.gz`) together on the GitHub release for tag `vX.Y.Z` at the reviewed commit. Do not attach private files. Test `sudo systemctl start agent-update.service` against the resulting feed.

The [GitHub workflow](../.github/workflows/check.yml) builds this commit and runs [the same project pipeline](../.aos/ci.json) that users run on a workstation. Exercise the Mac client on a disposable Linux workspace with `./scripts/check-ci-client /path/to/bin/aos`. Keep `aosd` and `aos-worker` next to it. Run `./scripts/check-runners` separately to test the actual SDK. For a release that changes operating modes, run the [mode checks](#check-mode-switches) on an idle commissioning host. Verify the default signed [action download](ci.md) on every published architecture after promotion.

## Build the standalone Linux ARM64 CLI

For a 64-bit ARM Linux runner, build the CLI from a trusted checkout. Use a musl C toolchain on the native host or Zig when cross-compiling.

```sh
rustup target add aarch64-unknown-linux-musl
./scripts/build-linux --arm64 --bin aos
file target/aarch64-unknown-linux-musl/release/aos
```

Use the resulting static executable as the `binary` input for a [CI action](ci.md) on an ARM64 runner or invoke it there directly. Like the x86-64 CLI, it measures completed child processes with the [Linux waitid syscall](https://man7.org/linux/man-pages/man2/wait.2.html) where permitted. CPU and memory measurements can be absent, for example on a restricted kernel. This source build covers the terminal runner only. To include the matching native adapters use `./scripts/assemble --arm64-cli`. The resulting `.build/release-arm64` directory has the same layout as the ARM64 action download. Keep `bin` and `os/runtime/ci` together. The signed workstation and its host updater still target x86-64.

## Check mode switches

Use a test host with an independent administrator connection. Record the initial mode and the process IDs of the console, T3 and worker. Finish editing, save desktop work and close clients before switching.

1. In combined mode, start a disposable check and confirm that `sudo agent-mode agents` refuses to interrupt it. Wait for the result.
2. Run `sudo agent-mode ci` and `sudo ./scripts/check-host`. Confirm that T3 and its gateway are inactive and the worker kept its process ID. Follow a job through the Mac client. A stopped T3 process may return 130. The unit must end inactive without entering failed state or restarting.
3. Switch to `agents` and repeat the host check. Confirm the worker and queue socket are gone, `aos check ci` rejects work, and the private T3 endpoint responds. Each T3 probe opens a client connection. Allow the gateway to go idle before the next switch.
4. Switch to `both`, verify the host and run a complete job. Confirm T3 stayed up, the console survived the switches and the desktop stayed off. Restore the initial mode if different. Check the selection again after a signed runtime update.

## What changes automatically

The manager checks the stable feed every 15 minutes with up to 90 seconds of jitter. The manager resolves the moving `latest` link once per check. `agent-os.signed` consists of the exact JSON file including its final newline, followed by the detached SSH signature. A single response keeps both parts on the same release even when GitHub caches links independently. The manager bounds and separates the bytes before it runs [OpenSSH verification](https://man.openbsd.org/ssh-keygen.1) in namespace `agent-os-v1`. Every check verifies the current trust file and expiry. After successful verification the manager downloads the archive from the signed version's tag. The GitHub action reads `aos-cli.signed` at its pinned tag. This separately signed document contains the host metadata, a format identifier and the archive size, SHA-256 and executable SHA-256 for each architecture. Each archive holds only `bin/aos` and its `os/runtime/ci` test adapters. The updater rejects command indexes as host releases and the action rejects host manifests as indexes.

When you use **Check now**, the manager adds a numeric two-minute window to the [GitHub download link](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases). This keeps a cached redirect from a scheduled check separate from a manual request. The worker supplies the time. The request marker contains no arguments. A manual check still makes one request for signed metadata, observes the cooldown and uses the same keys and sequence rules. GitHub may still take time to publish a new release.

Keep publishing both detached files for older installations. A missing or malformed combined file stops the new remote check. Offline verification also accepts older detached-only releases. If both representations exist they must agree exactly. Pass regular files to the offline verifier. The manifest is limited to 16 KiB and the SSH signature to 4 KiB.

The signed metadata binds repository, target, channel, sequence, version, commit, size, hash, validity window and reboot policy. The manager refuses older sequences and conflicting content at a known sequence. A new manifest lasts 90 days. Publish a fresh higher sequence before expiry. Expired metadata prevents new installation and activation. It does not stop a running machine.

A verified bundle contains the Rust binaries, UI, native policy, runtime, update manager, public signer and both sets of tool pins. The release manager verifies the bundle before extraction and fingerprints the unpacked files before switching. Tools are downloaded separately from the specified upstream URLs. Each archive has a pinned digest and a second digest for the unpacked files and permissions. The manager stages two components at a time and reserves 3 GiB beyond the estimated staging cost. Staging verifies all pinned tool trees. Full runtime activation checks them again offline. Each [verification](../os/update/integrity.py) reuses one 256 KiB buffer across files and checks file identity before and after each read.

When both releases support [early verification](../os/update/toolguard.py) and no package installation is pending, the candidate checks every pinned tool offline while the gateway is still open. The manager rechecks the signed release, expiry, operator hold and activity before closing the gateway. It checks activity again after closure. Only then can it stop services, select the candidate and grant one approval over a private socket.

The verifier keeps its evidence in memory for this switch. It rechecks the tool manifests and walks all paths again, comparing device, inode, mode, owner, group, link count, size and nanosecond modification and change times. A changed tree fails activation. This relies on the existing root-owned installation and trusted host filesystem. Bootstrap, recovery, older releases and package installs keep the synchronous offline check. A new process must verify the contents again.

Workspace tools switch at idle with the runtime. A change to the provider manifest triggers a T3 profile checkpoint. It uses filesystem clones where available and permits regular copies for incompatible files only when there is space for the whole profile plus a 768 MiB reserve. A provider upgrade requires a tested, signed Agent OS release. Workspace processes do not need root or permission to replace their binaries.

| Change | Behavior |
| --- | --- |
| Console, UI, CLI or agent instruction text only | Switch atomically, restart the console and check health. Existing jobs and T3 stay on their running processes. |
| Worker binary or CI SDK, including a concurrent instruction edit | Wait for idle, close the connection gate, restart the worker and console as enabled and check health. T3 stays running. |
| Runtime or provider set | Wait for idle. Stop the worker and T3. Checkpoint the T3 profile before a pin change. Apply policies, start services, check tool versions, socket responses and readable activity state. |
| Host reboot required | Record the boot ID. Check for idle again. A new boot consumes the request, preventing a reboot loop. |
| Default development profile | The signed list in `os/native/development.txt` is installed on first bootstrapping. An upgrade stages missing packages. If a required package is missing, the manager runs the full installation at idle even when the new release changes only a binary. Daily checks resolve Ubuntu updates independently of GitHub availability and apply them only at idle. |
| Host security and Firefox ESR | Ubuntu’s daily timers use the host security sources and the limited Mozilla source. Agent OS defers automatic restart until activity checks pass. |

The [restart decision](../os/update/stage.py) compares file names, types, permissions and contents. The CLI and worker resolve `os/runtime/ci` relative to their own executables. Tests can use these files directly through `aos ci sdk`. T3 and the system installer have no dependency on this SDK. The manager restarts the worker when these files change, even if the worker binary is identical. A change to the SDK directory itself, to a provider pin or to any other runtime file still requires the full runtime path, except for the instruction text below. A missing required package always requires provisioning.

The [agent instructions](../os/runtime/instructions.md) are an ordinary file with mode `0644`. Default Codex and Claude links resolve through `current` each time the file is opened. Existing sessions may keep previously read instructions. Editing that file alone does not require restarting T3 or the worker. Adding it, removing it, replacing it with a link or changing its permissions still requires full runtime activation. User-authored instruction files stay in place.

The manager checks the signature and the full release fingerprint, including the instructions and SDK, for every activation type. The running manager makes the decision, so upgrading an older manager can still restart T3. See the [verification timings and replay of eleven upgrades](benchmarks/0.9.8.md).

After a worker or console switch, the manager reads installed package versions from dpkg and publishes them with the new release number. It discards package plans from older releases. A failed inventory query leaves the verified release available and the next channel check retries the query.

The package planner checks signed Ubuntu origins, explicit versions, holds, dependencies and the complete simulated transaction. Before invoking APT offline, it verifies the same plan and all archive digests again. It rejects removals and downgrades. If package state drifts during staging, check the journal and request a new plan. APT package changes have their own recovery procedure and are outside the application slot rollback.

The manager samples pending work about every 20 seconds. At least 120 seconds of quiet start a 60-second drain. A new job, active T3 connection, desktop, other workspace process, maintenance hold, unreadable state or a long gap in observations resets the window. A reboot also checks host logins and package maintenance. This policy covers the managed workspace. Administrators of unrelated applications should use the hold file during other sensitive work.

If the manager stops after closing the connection gate, a durable boot record tells the next maintenance pass to reopen it. The next boot consumes the record without starting services recursively. A staged release that expires leaves the highest accepted sequence intact, releases the drain and allows independent host maintenance.

A release that fails activation is quarantined. Correct the fault and sign a higher sequence. Keep the previous slot and independent bootstrap manager for recovery. Signed application rollback cannot undo a broken distribution kernel, restore deleted projects or protect against an already compromised root account.

For background see the [systemd timer reference](https://www.freedesktop.org/software/systemd/man/latest/systemd.timer.html) and [Ubuntu automatic updates guide](https://documentation.ubuntu.com/server/how-to/software/automatic-updates/).
