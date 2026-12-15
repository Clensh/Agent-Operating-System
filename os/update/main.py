#!/usr/bin/python3 -I
"""Agent OS release manager. Only trusted, root-installed entry points run."""

from __future__ import annotations

import argparse
import fcntl
import os
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import activate
import channel
import gate
import idle
import mode
import stage
import toolchain
from common import (
    DATA,
    DRAIN,
    PENDING,
    STATUS,
    TRANSACTION,
    optional_state,
    report,
    service,
)


def maintain() -> None:
    if PENDING.exists():
        activate.apply()
    elif toolchain.PENDING.exists():
        toolchain.maintain()
    elif idle.needs_reboot():
        gate.reboot()
    elif DRAIN.exists():
        idle.reset()
        report("Active", "No further maintenance required.")


def check_remote() -> None:
    manual = channel.requested()
    channel.begin()
    try:
        with tempfile.TemporaryDirectory(dir=DATA) as work:
            stage.stage(Path(work), remote=True, manual=manual)
    finally:
        # A GitHub outage or expired release must not freeze package fixes.
        # Only the already installed release supplies this package list.
        if not PENDING.exists():
            toolchain.refresh(manual=manual)
    if not PENDING.exists():
        state = optional_state(STATUS)
        report(state["status"], state["detail"])


def command(op: str, directory: Path | None) -> None:
    if op == "preflight":
        mode.recover(booting=True)
        activate.recover(booting=True)
        gate.recover(booting=True)
        idle.reset()
        if not idle.needs_reboot() and optional_state(STATUS).get("status") == "Restarting":
            report("Active", "Restart completed. Agent OS is starting.")
        return
    if mode.recover():
        return
    if TRANSACTION.exists():
        activate.recover()
        return
    if gate.recover():
        return
    if op == "recover":
        if DRAIN.exists():
            idle.reset()
        return
    # The update lock is exclusive. A slow remote fetch must not keep an
    # already drained workstation closed to new work for its entire timeout.
    if op == "check" and directory is None and DRAIN.exists():
        maintain()
        return
    if op in ("check", "bootstrap", "stage"):
        if directory is not None:
            stage.stage(directory.resolve())
        else:
            if op != "check":
                raise ValueError("a local signed bundle is required")
            check_remote()
        if op == "bootstrap":
            activate.apply(initial=True)
        if op != "check":
            return
    maintain()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "op",
        choices=("bootstrap", "stage", "check", "maintain", "recover", "preflight"),
    )
    parser.add_argument("directory", nargs="?", type=Path)
    args = parser.parse_args()
    if os.geteuid() != 0 or os.uname().machine != "x86_64":
        sys.exit("Agent OS updates require root on a supported x86-64 host.")
    os.umask(0o022)
    DATA.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (DATA / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if args.op == "preflight":
                sys.exit("Another update is in progress. Cannot establish boot state.")
            return
        try:
            command(args.op, args.directory)
            dispatch = args.op == "maintain" and not TRANSACTION.exists() and channel.due()
        except Exception as exc:
            if TRANSACTION.exists():
                report("Recovery required", "Activation stopped. Retrying recovery.")
            elif optional_state(STATUS).get("status") != "Rolled back":
                idle.reset()
                report(
                    "Update delayed",
                    "Unable to verify or install this release. Check the update journal.",
                )
            print(f"Agent OS {args.op} failed ({type(exc).__name__})", file=sys.stderr)
            raise
    # Release the lock before starting the background check. Its own service
    # supplies the download timeout, low I/O priority and memory limit.
    if dispatch:
        service("start", "--no-block", "agent-update.service", timeout=10)


if __name__ == "__main__":
    main()
