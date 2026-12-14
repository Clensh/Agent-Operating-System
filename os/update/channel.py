"""Poll the fixed release channel. Client requests carry no parameters."""

from __future__ import annotations

import hashlib
import pwd
import stat
import subprocess
import time
from pathlib import Path

import artifact
from common import BOOT, DATA, DRAIN, optional_state, report, save

REQUEST = Path("/run/agent-os-user/update.requested")
LAST = DATA / "last-check.json"
CACHE = DATA / "channel-signature.json"
COOLDOWN = 120


def requested() -> bool:
    # Never open, parse, or follow a workspace-controlled file as root.
    try:
        info = REQUEST.lstat()
        return (
            stat.S_ISREG(info.st_mode)
            and info.st_size == 0
            and info.st_nlink == 1
            and info.st_uid == pwd.getpwnam("agent").pw_uid
        )
    except FileNotFoundError:
        return False


def due() -> bool:
    if DRAIN.exists() or not requested():
        return False
    last = optional_state(LAST)
    clock = last.get("clock")
    return not (
        last.get("boot") == BOOT.read_text()
        and type(clock) in (float, int)
        and 0 <= time.monotonic() - clock < COOLDOWN
    )


def begin() -> None:
    save(LAST, {"boot": BOOT.read_text(), "clock": time.monotonic(), "at": int(time.time())})
    if requested():
        try:
            REQUEST.unlink(missing_ok=True)
        except IsADirectoryError:
            pass  # The requester replaced it. Never recurse into their directory.
    report("Checking", "Checking the signed stable channel on GitHub.")


def fetch(directory: Path, trust: Path = artifact.TRUST) -> dict:
    """One HTTP request when unchanged. Reverify the exact bytes on every check."""
    latest = f"{artifact.RELEASES_URL}/latest/download"
    manifest = directory / artifact.MANIFEST
    signature = directory / artifact.SIGNATURE
    artifact.fetch(f"{latest}/{manifest.name}", manifest, 16384)
    digest = hashlib.sha256(manifest.read_bytes()).hexdigest()
    cached = optional_state(CACHE)
    saved = cached.get("signature")
    if cached.get("sha256") == digest and isinstance(saved, str) and len(saved) <= 4096:
        try:
            signature.write_text(saved, encoding="ascii")
            return artifact.verify(directory, trust)
        except (ValueError, subprocess.CalledProcessError):
            # A replaced signing key or a bad cache requires a fresh signature.
            signature.unlink(missing_ok=True)
    artifact.fetch(f"{latest}/{signature.name}", signature, 4096)
    meta = artifact.verify(directory, trust)
    save(CACHE, {"sha256": digest, "signature": signature.read_text(encoding="ascii")})
    return meta
