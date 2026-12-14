"""Default native development packages and idle-only patch maintenance."""

from __future__ import annotations

import subprocess
import time
from pathlib import Path

import gate
import idle
import packages
from common import (
    BOOT,
    CONFIG,
    CURRENT,
    DATA,
    PROFILE,
    active,
    clear,
    load,
    optional_state,
    report,
    save,
)

REQUIRED = DATA / "packages-required.json"
PENDING = DATA / "packages-pending.json"
CHECK_INTERVAL = 24 * 3600


def managed(slot: Path) -> bool:
    return (CONFIG / "owner").is_file() and (slot / "os/native/development.txt").is_file()


def sequence(slot: Path) -> int:
    return load(slot / "metadata.json")["sequence"]


def configure(slot: Path, action: str) -> None:
    subprocess.run([slot / "os/native/development", action], check=True, timeout=30)


def needs_provisioning(slot: Path) -> bool:
    return managed(slot) and load(REQUIRED).get("sequence") == sequence(slot)


def binary_upgrade(slot: Path) -> None:
    """Rebuild the display inventory after a verified worker or console switch."""
    if not managed(slot):
        return
    current = sequence(slot)
    if PENDING.exists() and load(PENDING).get("sequence") != current:
        clear(PENDING)
    if optional_state(PROFILE).get("sequence") != current:
        # Never relabel a plan or its previous check time. The next channel
        # check will resolve fresh candidates against the new release.
        record(slot, "Installed")


def record(slot: Path, status: str, *, checked=None, plan=None) -> None:
    previous = optional_state(PROFILE)
    if previous.get("sequence") != sequence(slot):
        previous = {}
    versions = packages.installed(packages.names(slot))
    data = {
        "sequence": sequence(slot),
        "status": status,
        "versions": versions,
        "checked": checked or previous.get("checked"),
        "changes": (plan or {}).get("versions", {}),
        "held": (plan or {}).get("held", previous.get("held", [])),
    }
    save(PROFILE, data, 0o644)


def provision(slot: Path, *, prepare: bool) -> None:
    """Also called by older release managers via the signed providers entry point."""
    if not managed(slot):
        return
    profile = packages.names(slot)
    missing = set(profile) - packages.installed(profile).keys()
    folder = packages.CACHE / "required"
    if prepare:
        if missing:
            plan = packages.prepare(profile, folder, upgrades=False)
            save(REQUIRED, {"sequence": sequence(slot), "plan": plan})
        elif REQUIRED.exists():
            clear(REQUIRED)
        return
    if missing:
        staged = load(REQUIRED)
        if staged.get("sequence") != sequence(slot):
            raise ValueError("no prepared packages for this release")
        configure(slot, "prepare")
        packages.apply(profile, folder, staged["plan"], upgrades=False)
    configure(slot, "links")
    clear(REQUIRED)
    clear(PENDING)
    record(slot, "Installed")


def due(now: int, state: dict) -> bool:
    checked = state.get("checked")
    return (
        state.get("status") == "Delayed"
        or type(checked) is not int
        or not 0 <= now - checked < CHECK_INTERVAL
    )


def refresh(*, manual: bool = False) -> None:
    if not managed(CURRENT) or PENDING.exists():
        return
    now = int(time.time())
    state = optional_state(PROFILE)
    if not manual and state.get("sequence") == sequence(CURRENT) and not due(now, state):
        return
    try:
        plan = packages.prepare(packages.names(CURRENT), packages.CACHE / "daily", upgrades=True)
        if plan["targets"]:
            save(PENDING, {"sequence": sequence(CURRENT), "plan": plan})
        record(
            CURRENT, "Waiting for idle" if plan["targets"] else "Up to date", checked=now, plan=plan
        )
    except Exception:
        record(CURRENT, "Delayed")
        raise


def maintain() -> None:
    staged = load(PENDING)
    if not managed(CURRENT) or staged.get("sequence") != sequence(CURRENT):
        clear(PENDING)
        idle.reset()
        return
    if active("apt-daily.service") or active("apt-daily-upgrade.service"):
        idle.reset()
        report("Waiting for idle", "Ubuntu package maintenance is running.")
        return
    if not idle.permitted(False):
        return
    # The boot gate also recovers a power loss between close and reopen here.
    save(gate.MARKER, {"boot": BOOT.read_text(), "purpose": "packages"})
    try:
        gate.close()
        if idle.reason(False):
            report("Waiting for idle", "Work resumed before the toolchain update.")
            return
        report("Updating tools", "Installing verified Ubuntu development packages.")
        try:
            configure(CURRENT, "prepare")
            packages.apply(
                packages.names(CURRENT), packages.CACHE / "daily", staged["plan"], upgrades=True
            )
            configure(CURRENT, "links")
            record(CURRENT, "Up to date", plan={"held": staged["plan"]["held"]})
        except Exception:
            # Do not keep draining a machine for a stale or damaged plan.
            record(CURRENT, "Delayed")
            raise
        finally:
            clear(PENDING)
        report("Active", "Ubuntu development package updates installed.")
    finally:
        gate.defer()
