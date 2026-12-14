"""Checkpoint T3's user-owned state before a provider migration.

This script runs with the workspace user's credentials, never as the operator.
Keep the failed migration for diagnosis. Never roll back source checkouts.
"""

import os
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

RESERVE = 768 * 1024**2


def clone_policy(source: Path) -> str:
    """Keep enough space for a worst-case fallback copy of the profile."""
    budget = shutil.disk_usage(source).free - RESERVE
    if budget <= 0:
        raise OSError("insufficient free space for T3 checkpoint")
    # T3 can store databases with Btrfs NOCOW. Their contents need a real
    # copy when a clone into a regular directory would return EINVAL.
    for folder, dirs, files in os.walk(source, onerror=raise_error):
        budget -= 4096 * (1 + len(dirs) + len(files))
        for name in files:
            budget -= (Path(folder) / name).lstat().st_size
            if budget <= 0:
                return "always"
    return "auto" if budget > 0 else "always"


def raise_error(error: OSError) -> None:
    raise error


def directory(path: Path) -> bool:
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return False
    if not stat.S_ISDIR(mode):
        raise ValueError("unexpected T3 state path")
    return True


def checkpoint(home: Path, sequence: int, action: str) -> None:
    base = home / ".t3"
    saved = home / f".t3.before-{sequence}"
    failed = home / f".t3.failed-{sequence}"
    temp = home / f".t3.copying-{sequence}"
    if action == "save":
        if any(directory(p) for p in (saved, failed, temp)) or not directory(base):
            raise ValueError("cannot safely checkpoint T3")
        policy = clone_policy(base)
        with tempfile.TemporaryDirectory(prefix=temp.name + "-", dir=home) as work:
            target = Path(work) / "profile"
            subprocess.run(
                [
                    "/bin/cp",
                    "--archive",
                    f"--reflink={policy}",
                    "--no-target-directory",
                    base,
                    target,
                ],
                timeout=100,
                check=True,
            )
            target.chmod(0o700)
            target.rename(saved)
    elif action == "restore":
        if directory(saved):
            if directory(base):
                if directory(failed):
                    raise ValueError("cannot replace an earlier failed profile")
                base.rename(failed)
            saved.rename(base)
        if not directory(base):
            raise ValueError("T3 profile missing after recovery")
    elif action == "discard":
        if directory(saved):
            shutil.rmtree(saved)
    else:
        raise ValueError("invalid checkpoint operation")


if __name__ == "__main__":
    if os.geteuid() == 0:
        sys.exit("Workspace credentials required")
    os.umask(0o077)
    checkpoint(Path("/home/agent"), int(sys.argv[1]), sys.argv[2])
