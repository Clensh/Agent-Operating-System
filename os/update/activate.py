"""Atomic release selection with a durable recovery record."""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import time

import health
import idle
import stage
from common import (BASE, BOOT, CURRENT, DATA, PENDING, REBOOT, RELEASES,
                    TRANSACTION, clear, load, report, save, service, sync_dir)

T3 = "agent-t3.service"
PROXY = "agent-t3-gateway.socket"
WORKER = "agent-worker.service"
CONSOLE = "agent-console.service"


def select(slot: Path) -> None:
    if slot.parent != RELEASES or not slot.name.isdecimal() or slot.is_symlink():
        raise ValueError("invalid release slot")
    link = BASE / ".new-current"
    link.unlink(missing_ok=True)
    link.symlink_to(slot.relative_to(BASE))
    os.replace(link, CURRENT)
    sync_dir(BASE)


def configure(root: Path) -> None:
    stage.components(root, prepare=False)
    subprocess.run([root / "os/runtime/install"], check=True, timeout=90)


def start(root: Path, kind: str) -> None:
    # A bad service may have exhausted its restart budget. Clear the failure
    # counter before testing a different binary, including on rollback.
    if kind == "runtime":
        configure(root)
    units = [CONSOLE,"agent-console.socket"]
    if kind != "live":
        units.append(WORKER)
    if kind == "runtime":
        units.extend([T3, PROXY, "agent-t3-gateway.service"])
    service("reset-failed", *units)
    service("start", "agent-console.socket")
    if kind == "runtime":
        service("start", "agent-os.target", "agent-console.socket", "agent-desktop.path", T3, PROXY)
        health.validate_providers()
    if kind != "live":
        service("start", WORKER)
    service("restart", CONSOLE)
    health.healthy(load(root / "metadata.json")["version"])


def close_gate() -> None:
    # First prevent new desktop and SSH-to-T3 requests, then recheck for a
    # turn/terminal that started after the most recent quiet observation.
    service("stop", PROXY, "agent-desktop.path")


def open_gate() -> None:
    service("start", "agent-desktop.path", PROXY)


def recover() -> None:
    tx = load(TRANSACTION)
    if not tx:
        return
    if tx["phase"] == "verified":
        finish(tx)
        return
    previous = RELEASES / str(tx["old"])
    kind = tx["kind"]
    if kind == "runtime":
        service("stop", PROXY, "agent-t3-gateway.service", T3)
    if kind != "live":
        service("stop", WORKER)
    select(previous)
    start(previous, kind)
    save(DATA / f"failed-{tx['new']}", {"at":int(time.time())})
    clear(PENDING)
    clear(TRANSACTION)
    idle.reset()
    report("Rolled back", "The candidate did not pass health checks. The previous release is active.")


def finish(tx: dict) -> None:
    if tx["reboot"]:
        save(REBOOT, {"boot":tx["boot"]})
    save(DATA / "active.json", {"current":tx["new"], "previous":tx.get("old")})
    clear(PENDING)
    clear(TRANSACTION)
    idle.reset()
    report("Active", "Release passed console, worker and T3 health checks.")


def apply(*, initial: bool = False) -> None:
    pending = load(PENDING)
    if not pending:
        return
    ledger = load(stage.LEDGER)
    target = RELEASES / str(pending["sequence"])
    if (load(target / "metadata.json") != ledger
            or any(pending.get(k) != v for k,v in ledger.items())):
        raise ValueError("uncommitted staging record")
    if pending["expires"] <= time.time():
        idle.reset()
        raise ValueError("release expired before activation")
    kind = stage.kind(target)
    if initial:
        if CURRENT.exists() or kind != "runtime":
            raise ValueError("bootstrap requires an unprovisioned installation")
        select(target)
        start(target, kind)
        finish({"new":pending["sequence"], "reboot":pending["reboot"], "boot":BOOT.read_text()})
        return
    if kind != "live" and not idle.permitted(pending["reboot"]):
        return
    previous = load(CURRENT / "metadata.json")
    tx = {"new":pending["sequence"], "old":previous["sequence"], "phase":"switching",
          "reboot":pending["reboot"], "boot":BOOT.read_text(), "kind":kind}
    save(TRANSACTION, tx)
    try:
        if kind != "live":
            close_gate()
            if idle.reason(pending["reboot"]):
                open_gate()
                idle.reset()
                clear(TRANSACTION)
                report("Waiting for idle", "Work resumed during the final check.")
                return
            service("stop", WORKER)
            if kind == "runtime":
                service("stop", T3)
        select(target)
        if kind == "worker":
            open_gate()
        start(target, kind)
        tx["phase"] = "verified"
        save(TRANSACTION,tx)
        finish(tx)
    except Exception:
        recover()
        raise


def reboot() -> None:
    if not idle.permitted(True):
        return
    close_gate()
    try:
        if idle.reason(True) or not idle.needs_reboot():
            open_gate()
            idle.reset()
            report("Deferred", "Work resumed or the reboot is no longer needed.")
            return
        report("Restarting", "Applying pending system changes.")
        os.sync()
        service("reboot")
    except Exception:
        open_gate()
        idle.reset()
        raise
