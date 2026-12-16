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
PROFILE = CONFIG / "development.json"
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


def optional_state(file: Path) -> dict:
    """Best-effort cache and display data only. Never use for activation decisions."""
    try:
        value = load(file)
        return value if isinstance(value, dict) else {}
    except (OSError, ValueError):
        return {}


def clear(file: Path) -> None:
    file.unlink(missing_ok=True)
    sync_dir(file.parent)


def versions(slot: Path) -> dict:
    entries = optional_state(slot / "os/providers.json") | optional_state(
        slot / "os/runtime/tools.json"
    )
    result = {}
    for name, pin in entries.items():
        if isinstance(pin, dict) and isinstance(pin.get("version"), str):
            result[name] = pin["version"]
            if name in {"node", "node24"} and isinstance(pin.get("npm"), str):
                result["npm" + name.removeprefix("node")] = pin["npm"]
    return result


def report(status: str, detail: str, *, checked: bool = False) -> None:
    current = optional_state(STATUS)
    pending = optional_state(PENDING)
    active_slot = optional_state(CURRENT / "metadata.json")
    profile = optional_state(PROFILE)
    if profile.get("sequence") != active_slot.get("sequence"):
        profile = {}
    if profile and not (
        isinstance(profile.get("versions"), dict)
        and isinstance(profile.get("changes"), dict)
        and isinstance(profile.get("held"), list)
    ):
        profile = {}
    installed = versions(CURRENT)
    changes = {}
    if pending and type(pending.get("sequence")) is int:
        for name, version in versions(RELEASES / str(pending["sequence"])).items():
            if installed.get(name) != version:
                changes[name] = version
    value = {
        "channel": CHANNEL,
        "status": status,
        "detail": detail,
        "checked": int(time.time()) if checked else current.get("checked"),
        "pending": pending.get("version"),
        "activation": pending.get("activation"),
        "reboot": pending.get("reboot", False),
        "attempted": optional_state(DATA / "last-check.json").get("at"),
        "sequence": active_slot.get("sequence"),
        "version": active_slot.get("version"),
        "commit": active_slot.get("commit"),
        "components": installed,
        "changes": changes,
        "development": {
            "status": profile.get("status"),
            "checked": profile.get("checked"),
            "installed": len(profile.get("versions") or {}),
            "pending": len(profile.get("changes") or {}),
            "held": len(profile.get("held") or []),
        }
        if profile
        else None,
    }
    if value != current:
        save(STATUS, value, 0o644)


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
