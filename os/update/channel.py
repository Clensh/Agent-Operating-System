"""Poll the fixed release channel. Client requests carry no parameters."""

from __future__ import annotations

import pwd
import stat
import time
from pathlib import Path

import artifact
from common import BOOT, DATA, DRAIN, optional_state, report, save

REQUEST = Path("/run/agent-os-user/update.requested")
LAST = DATA / "last-check.json"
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


def fetch(directory: Path, trust: Path = artifact.TRUST, *, manual=False) -> dict:
    """Resolve the moving latest tag only once per check."""
    # A previous poll can leave a cached redirect to a previous release.
    # Group manual requests across machines without accepting any client input.
    window = int(time.time()) // COOLDOWN if manual else None
    return artifact.fetch_signed(
        f"{artifact.RELEASES_URL}/latest/download", directory, trust, check_window=window
    )
