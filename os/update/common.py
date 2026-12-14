"""Small, root-owned filesystem and service primitives for Agent OS updates."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

BASE = Path("/opt/agent-os")
RELEASES = BASE / "releases"
CURRENT = BASE / "current"
CONFIG = Path("/etc/agent-os")
DATA = Path("/var/lib/agent-os-update")
PENDING = DATA / "pending.json"
TRANSACTION = DATA / "transaction.json"
TRUST = CONFIG / "release-signers"
DRAIN = CONFIG / "drain"
STATUS = CONFIG / "update.json"
REBOOT = DATA / "needs-reboot"
BOOT = Path("/proc/sys/kernel/random/boot_id")
CHANNEL = "stable"


def sync_dir(folder: Path) -> None:
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def atomic(file: Path, data: bytes, mode: int = 0o600) -> None:
    """Readers see the full old record or the full new one after a crash."""
    with tempfile.NamedTemporaryFile(dir=file.parent, delete=False) as handle:
        tmp = Path(handle.name)
        try:
            handle.write(data)
            handle.flush()
            os.fchmod(handle.fileno(), mode)
            os.fsync(handle.fileno())
            os.replace(tmp, file)
            sync_dir(file.parent)
        finally:
            tmp.unlink(missing_ok=True)


def save(file: Path, value: dict, mode: int = 0o600) -> None:
    atomic(file, json.dumps(value, sort_keys=True).encode() + b"\n", mode)


def load(file: Path) -> dict:
    try:
        return json.loads(file.read_bytes())
    except FileNotFoundError:
        return {}


def clear(file: Path) -> None:
    file.unlink(missing_ok=True)
    sync_dir(file.parent)


def report(status: str, detail: str, *, checked: bool = False) -> None:
    current = load(STATUS)
    pending = load(PENDING)
    save(
        STATUS,
        {
            "channel": CHANNEL,
            "status": status,
            "detail": detail,
            "checked": int(time.time()) if checked else current.get("checked"),
            "pending": pending.get("version"),
        },
        0o644,
    )


def service(*args: str, timeout: int = 80) -> None:
    subprocess.run(["systemctl", *args], check=True, timeout=timeout)


def active(unit: str) -> bool:
    # Failed or unknown units are not evidence of an idle machine.
    result = subprocess.run(
        ["systemctl", "show", unit, "-p", "ActiveState", "--value"],
        timeout=5,
        capture_output=True,
        check=True,
        text=True,
    )
    return result.stdout.strip() != "inactive"


def run_agent(*args: str, timeout: int = 10) -> bytes:
    return subprocess.run(
        [
            "setpriv",
            "--reuid=agent",
            "--regid=agent",
            "--clear-groups",
            "--no-new-privs",
            "env",
            "-i",
            "HOME=/home/agent",
            "PATH=/usr/local/bin:/opt/agent-os/sdk/bin:/usr/bin:/bin",
            "NPM_CONFIG_UPDATE_NOTIFIER=false",
            "LANG=C.UTF-8",
            "DISABLE_AUTOUPDATER=1",
            "DO_NOT_TRACK=1",
            *args,
        ],
        cwd="/home/agent",
        check=True,
        timeout=timeout,
        stdout=subprocess.PIPE,
        stdin=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).stdout
