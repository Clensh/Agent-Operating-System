"""Return unused loop-image extents to the host before staging a verified update."""

from __future__ import annotations

import re
import stat
import subprocess
import time
from pathlib import Path

import common

HOST = Path("/var/lib/agent-os-host")
BLOCK = Path("/sys/block")
OWNER = 0
IMAGE_BYTES = 12 << 30
COOLDOWN = 24 * 60 * 60


def managed_volume(short: list[Path]) -> Path | None:
    # Only the layout created by os/host/create-volume qualifies. Native
    # disks, arbitrary loop mounts and every unrelated filesystem stay out.
    image, volume = HOST / "disk.btrfs", HOST / "volume"
    base, disk, mount = (p.lstat() for p in (HOST, image, volume))
    if not (
        HOST.resolve(strict=True) == HOST
        and base.st_uid == disk.st_uid == mount.st_uid == OWNER
        and stat.S_ISDIR(base.st_mode) and not base.st_mode & 0o077
        and stat.S_ISREG(disk.st_mode) and not disk.st_mode & 0o077
        and stat.S_ISDIR(mount.st_mode) and not mount.st_mode & 0o022
        and disk.st_nlink == 1 and disk.st_size == IMAGE_BYTES
        and disk.st_dev == base.st_dev
        and all(path.stat().st_dev == disk.st_dev for path in short)
    ):
        return None
    status = subprocess.run(
        ["/usr/bin/findmnt", "-rn", "-o", "FSTYPE,SOURCE,FSROOT", "--mountpoint", str(volume)],
        capture_output=True, check=True, text=True, timeout=3,
    )
    match = re.fullmatch(r"btrfs /dev/(loop[0-9]+) /\n?", status.stdout)
    if not match:
        return None
    backing = BLOCK / match[1] / "loop/backing_file"
    if backing.read_bytes() != bytes(image) + b"\n":
        return None
    return volume


def reclaim(short: list[Path], marker: Path) -> bool:
    # The update lock serializes attempts. Record one before the syscall
    # so even a timeout or interrupted check cannot cause a retry loop.
    try:
        now = int(time.time())
        if not short:
            return False
        if marker.exists():
            payload = common.load(marker)
            previous = payload.get("attempt") if isinstance(payload, dict) else None
            if type(previous) is not int or previous <= 0 or now - previous < COOLDOWN:
                return False
        volume = managed_volume(short)
        if volume is None:
            return False
        common.save(marker, {"attempt": now})
        subprocess.run(
            ["/usr/sbin/fstrim", "--minimum", "1048576", "--", str(volume)],
            capture_output=True, check=True, timeout=15,
        )
        return True
    except (OSError, ValueError, TypeError, RuntimeError, subprocess.SubprocessError):
        return False
