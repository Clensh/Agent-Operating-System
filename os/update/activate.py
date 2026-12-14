"""Atomic release selection with a durable recovery record."""

from __future__ import annotations

import os
import subprocess
import time
from pathlib import Path

import health
import idle
import slots
import stage
from common import (
    BASE,
    BOOT,
    CONFIG,
    CURRENT,
    DATA,
    PENDING,
    REBOOT,
    RELEASES,
    TRANSACTION,
    clear,
    load,
    report,
    run_agent,
    save,
    service,
    sync_dir,
)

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
    if (CONFIG / "owner").is_file() and (root / "os/native/policy").exists():
        for script in ("policy", "resources"):
            subprocess.run([root / "os/native" / script], check=True, timeout=30)
    subprocess.run([root / "os/runtime/install"], check=True, timeout=90)


def profile(tx: dict, action: str) -> None:
    if tx.get("profile") and (action == "save" or tx.get("checkpointed")):
        script = Path(__file__).with_name("t3state.py").resolve()
        run_agent("/usr/bin/python3", "-I", str(script), str(tx["new"]), action, timeout=115)
        if action != "discard":
            os.sync()


def start(root: Path, kind: str) -> None:
    # A bad service may have exhausted its restart budget. Clear the failure
    # counter before testing a different binary, including on rollback.
    if kind == "runtime":
        configure(root)
    units = [CONSOLE, "agent-console.socket"]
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


def recover(*, booting: bool = False) -> None:
    tx = load(TRANSACTION)
    if not tx:
        return
    if tx["phase"] == "verified":
        finish(tx)
        return
    previous = RELEASES / str(tx["old"])
    kind = tx["kind"]
    if not booting and kind == "runtime":
        service("stop", PROXY, "agent-t3-gateway.service", T3)
    if not booting and kind != "live":
        service("stop", WORKER)
    profile(tx, "restore")
    select(previous)
    if booting:
        # The boot gate is a prerequisite of these services. No recursive
        # starts, and no new runs on a partially installed release.
        if kind == "runtime":
            configure(previous)
    else:
        start(previous, kind)
        open_gate()
    save(DATA / f"failed-{tx['new']}", {"at": int(time.time())})
    clear(PENDING)
    clear(TRANSACTION)
    idle.reset()
    report("Rolled back", "The candidate did not pass health checks. The previous release is active.")


def finish(tx: dict) -> None:
    subprocess.run([CURRENT / "os/update/promote"], check=True, timeout=60)
    if tx["reboot"]:
        save(REBOOT, {"boot": tx["boot"]})
    save(DATA / "active.json", {"current": tx["new"], "previous": tx.get("old")})
    clear(PENDING)
    clear(TRANSACTION)
    idle.reset()
    report("Active", "Release passed console, worker and T3 health checks.")
    try:
        profile(tx, "discard")
        slots.prune(tx["new"], tx.get("old"))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        # A retention failure is not an activation failure.
        print(f"Release cleanup deferred ({type(error).__name__})")


def apply(*, initial: bool = False) -> None:
    pending = load(PENDING)
    if not pending:
        return
    ledger = load(stage.LEDGER)
    target = RELEASES / str(pending["sequence"])
    if load(target / "metadata.json") != ledger or any(pending.get(k) != v for k, v in ledger.items()):
        raise ValueError("uncommitted staging record")
    if pending["expires"] <= time.time():
        idle.reset()
        raise ValueError("release expired before activation")
    if not initial and (CONFIG / "hold").exists():
        idle.reset()
        report("On hold", "Release activation paused by the operator.")
        return
    kind = pending["activation"]
    if not initial and kind != "live" and not idle.permitted(pending["reboot"]):
        return
    if pending["fingerprint"] != slots.fingerprint(target) or stage.kind(target) != kind:
        raise ValueError("the staged release has changed")
    if initial:
        if CURRENT.exists() or kind != "runtime":
            raise ValueError("bootstrap requires an unprovisioned installation")
        select(target)
        start(target, kind)
        finish({"new": pending["sequence"], "reboot": pending["reboot"], "boot": BOOT.read_text()})
        return
    previous = load(CURRENT / "metadata.json")
    tx = {
        "new": pending["sequence"],
        "old": previous["sequence"],
        "phase": "switching",
        "reboot": pending["reboot"],
        "boot": BOOT.read_text(),
        "kind": kind,
        "profile": not stage.equal_files(CURRENT / "os/providers.json", target / "os/providers.json"),
    }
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
                profile(tx, "save")
                if tx["profile"]:
                    tx["checkpointed"] = True
                    save(TRANSACTION, tx)
        select(target)
        if kind == "worker":
            open_gate()
        start(target, kind)
        tx["phase"] = "verified"
        save(TRANSACTION, tx)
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
