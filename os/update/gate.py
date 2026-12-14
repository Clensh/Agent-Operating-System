"""Close workspace entry points only inside a recoverable operation."""

import os

import idle
import roles
from common import BOOT, DATA, clear, load, report, save, service

PROXY = "agent-t3-gateway.socket"
MARKER = DATA / "reboot-gate.json"


def close() -> None:
    service("stop", PROXY, "agent-desktop.path")


def reopen() -> None:
    if roles.enabled("agents"):
        service("start", "agent-desktop.path", PROXY)


def defer() -> None:
    reopen()
    idle.reset()
    clear(MARKER)


def recover(*, booting: bool = False) -> bool:
    """Finish an interrupted reboot attempt before starting any more maintenance."""
    if not MARKER.exists():
        return False
    if load(MARKER)["boot"] != BOOT.read_text():
        # The default target itself starts the socket and desktop path. The
        # boot service must never request a unit that waits for that service.
        clear(MARKER)
        return False
    if booting or idle.shutdown_pending():
        return True
    defer()
    report("Deferred", "Maintenance interrupted. Checking for idle again.")
    return True


def reboot() -> None:
    if not idle.permitted(True):
        return
    # A kill after systemctl stop must not leave the workstation unreachable.
    # This marker survives even if error handling clears the public drain flag.
    save(MARKER, {"boot": BOOT.read_text()})
    try:
        close()
        # Flushes can outlast the entire quiet interval. Check logins, package
        # activity and the reboot request after any slow disk work.
        os.sync()
        if idle.reason(True) or not idle.needs_reboot():
            defer()
            report("Deferred", "Work resumed or the reboot is no longer needed.")
            return
        report("Restarting", "Applying pending system changes.")
        service("reboot")
    except Exception:
        if not idle.shutdown_pending():
            defer()
        raise
