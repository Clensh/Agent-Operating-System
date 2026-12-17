"""Stage verified complete releases alongside the running version."""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import tempfile
import time
from pathlib import Path

import artifact
import channel
import reserve
import slots
import toolchain
from common import CURRENT, DATA, PENDING, RELEASES, load, report, save, sync_dir

LEDGER = DATA / "highest.json"
MIN_FREE = 3 << 30


def space() -> None:
    def short() -> list[Path]:
        return [p for p in (Path("/"), RELEASES, DATA) if shutil.disk_usage(p).free < MIN_FREE]

    low = short()
    if low and (not reserve.reclaim(low, DATA / "last-reclaim.json") or short()):
        raise OSError("insufficient free disk reserve")


def components(root: Path, prepare: bool) -> None:
    argv = [
        "/usr/bin/python3",
        "-I",
        str(root / "os/runtime/providers.py"),
        str(root / "os/providers.json"),
    ]
    if prepare:
        argv.append("--prepare-only")
    elif (root / "os/runtime/sdk_bundle.py").exists():
        argv.append("--activate-only")
    subprocess.run(argv, check=True, timeout=1700)


def equal_files(
    a: Path,
    b: Path,
    *,
    defer: Path | None = None,
    guidance: Path | None = None,
) -> bool:
    """Compare release contents for service selection, after signature checks."""
    try:
        a_stat = a.lstat()
        b_stat = b.lstat()
        mode = a_stat.st_mode
        if mode != b_stat.st_mode:
            return False
    except FileNotFoundError:
        return False
    if stat.S_ISREG(mode):
        # The guidance link resolves through current on every read. Only
        # the contents of an existing 0644 file can change without a restart.
        if a == guidance and stat.S_IMODE(mode) == 0o644:
            return True
        if a_stat.st_size != b_stat.st_size:
            return False
        return a.read_bytes() == b.read_bytes()
    if not stat.S_ISDIR(mode):
        return False
    if a == defer:
        return True
    children = list(a.iterdir())
    return {p.name for p in children} == {p.name for p in b.iterdir()} and all(
        equal_files(p, b / p.name, defer=defer, guidance=guidance) for p in children
    )


def kind(root: Path, active: Path = CURRENT) -> str:
    # CI commands resolve their SDK relative to the running executable.
    # Reload both together. T3 and the system installer never load this tree.
    sdk = root / "os/runtime/ci"
    if (
        not active.exists()
        or not equal_files(
            root / "os",
            active / "os",
            defer=sdk,
            guidance=root / "os/runtime/instructions.md",
        )
        or toolchain.needs_provisioning(root)
    ):
        return "runtime"
    if not equal_files(root / "bin/aos-worker", active / "bin/aos-worker") or (
        sdk.is_dir() and not equal_files(sdk, active / "os/runtime/ci")
    ):
        return "worker"
    return "live"


def stage(directory: Path, *, remote: bool = False, manual: bool = False) -> dict | None:
    meta = channel.fetch(directory, manual=manual) if remote else artifact.verify(directory)
    ledger = load(LEDGER)
    if not artifact.newer(meta, ledger):
        if (DATA / f"failed-{meta['sequence']}").exists():
            report(
                "Rolled back",
                "The last activation failed. Waiting for a newer signed build.",
                checked=True,
            )
        elif PENDING.exists():
            report("Staged", "Verified and ready. Waiting for safe activation.", checked=True)
        elif load(CURRENT / "metadata.json") == meta:
            report("Up to date", "Running the latest verified stable release.", checked=True)
        else:
            raise ValueError("the active release does not match the verified channel")
        return None
    report("Preparing", "Verifying the release and its pinned tools.")
    space()
    file = directory / artifact.BUNDLE
    if remote:
        url = f"{artifact.RELEASES_URL}/download/v{meta['version']}/{artifact.BUNDLE}"
        artifact.fetch(url, file, meta["size"])
    target = RELEASES / str(meta["sequence"])
    with tempfile.TemporaryDirectory(dir=RELEASES) as tmp:
        local = None if remote else Path(tmp) / artifact.BUNDLE
        verified = artifact.verify_bundle(file, meta, local)
        path = Path(tmp) / "system"
        path.mkdir(mode=0o755)
        artifact.unpack(verified, path)
        save(path / "metadata.json", meta, 0o644)
        if target.exists():
            # A previous power loss may leave a fully staged but unrecorded release.
            if target.resolve() == CURRENT.resolve():
                raise ValueError("refusing to overwrite the running release")
            shutil.rmtree(target)
        path.rename(target)
    sync_dir(RELEASES)
    components(target, prepare=True)
    space()
    os.sync()
    pending = dict(
        meta,
        activation=kind(target),
        staged=int(time.time()),
        fingerprint=slots.fingerprint(target),
    )
    save(PENDING, pending)
    save(LEDGER, meta)
    report("Staged", "Verified and ready. Waiting for safe activation.", checked=True)
    return pending
