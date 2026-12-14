#!/usr/bin/python3 -I
"""Switch idle Agent OS workstations between agents, CI and combined operation."""

import argparse
import fcntl
import json
import os
import subprocess
import sys
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import gate
import health
import idle
import roles
from common import (
    CURRENT,
    DATA,
    DRAIN,
    PENDING,
    TRANSACTION,
    clear,
    load,
    save,
    service,
)

JOURNAL = DATA / "mode-change.json"
WORKER = "agent-worker.service"
T3 = "agent-t3.service"


def reconcile(*, initialize: bool = False) -> None:
    """Leave shared services and already-running roles alone."""
    agents = roles.enabled("agents")
    ci = roles.enabled("ci")
    if not ci:
        service("stop", WORKER)
    if not agents:
        gate.close()
        service("stop", "agent-t3-gateway.service", T3)
    if ci:
        service("start", WORKER)
    if agents:
        service("start", T3)
        if initialize:
            service("start", "agent-initialize.service", timeout=100)
        gate.reopen()
    health.healthy(load(CURRENT / "metadata.json")["version"])


def recover(*, booting: bool = False) -> bool:
    if not JOURNAL.exists():
        return False
    tx = load(JOURNAL)
    roles.select(tx["old"])
    # The boot gate is itself a prerequisite of the workstation services.
    if not booting:
        reconcile()
    clear(JOURNAL)
    idle.reset()
    return True


def change(name: str) -> None:
    if JOURNAL.exists():
        recover()
    old = roles.current()
    if name == old:
        return
    if (
        any(
            p.exists()
            for p in (
                PENDING,
                TRANSACTION,
                DRAIN,
                gate.MARKER,
                DATA / "packages-pending.json",
            )
        )
        or idle.shutdown_pending()
        or idle.needs_reboot()
    ):
        raise RuntimeError("maintenance pending")
    if reason := idle.reason(False):
        raise RuntimeError(reason)
    save(JOURNAL, {"old": old})
    try:
        save(DRAIN, {}, 0o644)
        gate.close()
        if reason := idle.reason(False):
            raise RuntimeError(reason)
        roles.select(name)
        reconcile(initialize="agents" not in roles.MODES[old])
        clear(JOURNAL)
        idle.reset()
    except Exception:
        recover()
        raise


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "name", choices=["status", *roles.MODES], nargs="?", default="status"
    )
    parser.add_argument("--provision", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.provision or args.name != "status":
        if os.geteuid() != 0:
            sys.exit("Changing mode requires the workstation administrator.")
        os.umask(0o022)
        if args.provision:
            # The installer already holds the common lock during activation.
            roles.provision(None if args.name == "status" else args.name)
            return
        with (DATA / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            fd = os.open(roles.CONFIG / "modes", os.O_RDONLY | os.O_DIRECTORY)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                change(args.name)
            finally:
                os.close(fd)
    print(
        json.dumps(
            {
                "mode": roles.current(),
                "agents": roles.enabled("agents"),
                "ci": roles.enabled("ci"),
            }
        )
    )


if __name__ == "__main__":
    try:
        main()
    except BlockingIOError:
        sys.exit("Update or mode change in progress.")
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
