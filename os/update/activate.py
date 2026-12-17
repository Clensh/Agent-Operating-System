"""Atomic release selection with a durable recovery record."""

from __future__ import annotations

import os
import subprocess
import time
from collections.abc import Callable
from contextlib import nullcontext
from pathlib import Path

import gate
import health
import idle
import roles
import slots
import stage
import toolchain
import toolguard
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


def configure(root: Path, install: Callable[[], None] | None = None) -> None:
    if install is None:
        stage.components(root, prepare=False)
    else:
        install()
    if (CONFIG / "owner").is_file() and (root / "os/native/policy").exists():
        for script in ("policy", "resources"):
            subprocess.run([root / "os/native" / script], check=True, timeout=30)
    subprocess.run([root / "os/runtime/install"], check=True, timeout=90)


def profile(tx: dict, action: str) -> None:
    if tx.get("profile") and (action == "save" or tx.get("checkpointed")):
        script = Path(__file__).with_name("t3state.py").resolve()
        run_agent(
            "/usr/bin/python3", "-I", str(script), str(tx["new"]), action, timeout=115
        )
        if action != "discard":
            os.sync()


def start(root: Path, kind: str, install: Callable[[], None] | None = None) -> None:
    # A bad service may have exhausted its restart budget. Clear the failure
    # counter before testing a different binary, including on rollback.
    if kind == "runtime":
        configure(root, install)
    units = [CONSOLE, "agent-console.socket"]
    if kind != "live":
        units.append(WORKER)
    if kind == "runtime":
        units.extend([T3, gate.PROXY, "agent-t3-gateway.service"])
    service("reset-failed", *units)
    service("start", "agent-console.socket")
    if kind == "runtime":
        service("start", "agent-os.target", "agent-console.socket")
        if roles.enabled("agents"):
            service("start", "agent-desktop.path", T3, gate.PROXY)
        health.validate_providers()
    if kind != "live" and roles.enabled("ci"):
        service("start", WORKER)
    service("restart", CONSOLE)
    health.healthy(load(root / "metadata.json")["version"])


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
        service("stop", gate.PROXY, "agent-t3-gateway.service", T3)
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
        gate.reopen()
    save(DATA / f"failed-{tx['new']}", {"at": int(time.time())})
    clear(PENDING)
    clear(TRANSACTION)
    idle.reset()
    report(
        "Rolled back",
        "The candidate did not pass health checks. The previous release is active.",
    )


def finish(tx: dict) -> None:
    subprocess.run([CURRENT / "os/update/promote"], check=True, timeout=60)
    if tx.get("kind") in ("worker", "live"):
        try:
            toolchain.binary_upgrade(CURRENT)
        except (OSError, RuntimeError, ValueError, subprocess.SubprocessError):
            # A temporary dpkg query failure must not block a healthy boot.
            # The next channel check refreshes mismatched inventory versions.
            print("Development inventory unavailable. Retrying at the next check.")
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


def _paused(pending: dict, *, initial: bool) -> bool:
    if pending["expires"] <= time.time():
        if initial:
            raise ValueError("release expired before installation")
        # A signed but expired candidate is terminal. Preserve the highest
        # accepted sequence and allow independent OS maintenance to proceed.
        save(
            DATA / f"failed-{pending['sequence']}",
            {"reason": "expired", "at": int(time.time())},
        )
        clear(PENDING)
        idle.reset()
        report(
            "Expired", "The staged release expired. Waiting for a newer signed release."
        )
        return True
    if not initial and (CONFIG / "hold").exists():
        idle.reset()
        report("On hold", "Release activation paused by the operator.")
        return True
    return False


def _still_ready(target: Path, pending: dict, ledger: dict) -> bool:
    # Slow tool IO can outlast the remaining validity window. Redo every
    # mutable admission check before writing the journal or closing the gate.
    if (
        load(PENDING) != pending
        or load(stage.LEDGER) != ledger
        or load(target / "metadata.json") != ledger
        or not _valid_target(target, pending)
        or toolchain.needs_provisioning(target)
    ):
        raise ValueError("the staged release has changed during verification")
    return not _paused(pending, initial=False) and not _resumed(pending)


def _resumed(pending: dict, *, closed: bool = False) -> bool:
    if not idle.reason(pending["reboot"]):
        return False
    if closed:
        gate.reopen()
    idle.reset()
    if closed:
        clear(TRANSACTION)
    report("Waiting for idle", "Work resumed during the final check.")
    return True


def _valid_target(target: Path, pending: dict) -> bool:
    return (
        pending["fingerprint"] == slots.fingerprint(target)
        and stage.kind(target) == pending["activation"]
    )


def apply(*, initial: bool = False) -> None:
    pending = load(PENDING)
    if not pending:
        return
    ledger = load(stage.LEDGER)
    target = RELEASES / str(pending["sequence"])
    if (
        not ledger
        or load(target / "metadata.json") != ledger
        or any(pending.get(k) != v for k, v in ledger.items())
    ):
        raise ValueError("uncommitted staging record")
    if _paused(pending, initial=initial):
        return
    kind = pending["activation"]
    if not initial and kind != "live" and not idle.permitted(pending["reboot"]):
        return
    if not _valid_target(target, pending):
        raise ValueError("the staged release has changed")
    if initial:
        if CURRENT.exists() or kind != "runtime":
            raise ValueError("bootstrap requires an unprovisioned installation")
        select(target)
        start(target, kind)
        finish(
            {
                "new": pending["sequence"],
                "reboot": pending["reboot"],
                "boot": BOOT.read_text(),
            }
        )
        return
    # Only signed candidates supporting the one-shot offline protocol can
    # prepare a switch ahead of the gate. Keep the synchronous path for
    # package changes, bootstrap, older versions and all rollback attempts.
    early = (
        kind == "runtime"
        and (target / "os/update/toolguard.py").is_file()
        and not toolchain.needs_provisioning(target)
    )
    verification = (
        toolguard.verified(target / "os/runtime/providers.py", target / "os/providers.json")
        if early
        else nullcontext()
    )
    with verification as install:
        if install is not None and not _still_ready(target, pending, ledger):
            return
        _switch(target, pending, install)


def _switch(target: Path, pending: dict, install: Callable[[], None] | None) -> None:
    kind = pending["activation"]
    previous = load(CURRENT / "metadata.json")
    tx = {
        "new": pending["sequence"],
        "old": previous["sequence"],
        "phase": "switching",
        "reboot": pending["reboot"],
        "boot": BOOT.read_text(),
        "kind": kind,
        "profile": (roles.enabled("agents") or Path("/home/agent/.t3").is_dir())
        and not stage.equal_files(
            CURRENT / "os/providers.json", target / "os/providers.json"
        ),
    }
    save(TRANSACTION, tx)
    try:
        if kind != "live":
            gate.close()
            if _resumed(pending, closed=True):
                return
            report(
                "Activating",
                "Switching CI files and checking the console."
                if kind == "worker"
                else "Applying runtime changes and checking enabled services.",
            )
            service("stop", WORKER)
            if kind == "runtime":
                service("stop", T3)
                profile(tx, "save")
                if tx["profile"]:
                    tx["checkpointed"] = True
                    save(TRANSACTION, tx)
        select(target)
        if kind == "worker":
            gate.reopen()
        start(target, kind, install)
        tx["phase"] = "verified"
        save(TRANSACTION, tx)
        finish(tx)
    except Exception:
        recover()
        raise
