"""Checkpoint T3's user-owned state before a provider migration.

This script runs with the workspace user's credentials, never as the operator.
Keep the failed migration for diagnosis. Never roll back source checkouts.
"""

import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path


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
        # Require a same-filesystem clone to avoid doubling a large profile.
        subprocess.run(
            ["/bin/cp", "--archive", "--reflink=always", "--no-target-directory", base, temp],
            timeout=100,
            check=True,
        )
        temp.chmod(0o700)
        temp.rename(saved)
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
