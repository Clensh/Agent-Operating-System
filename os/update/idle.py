"""Maintenance fails closed if activity cannot be established."""

from __future__ import annotations

import json
import pwd
import subprocess
import time
from pathlib import Path

from common import (
    BASE,
    BOOT,
    CONFIG,
    DATA,
    DRAIN,
    REBOOT,
    RELEASES,
    active,
    clear,
    load,
    report,
    run_agent,
    save,
)

QUIET = DATA / "quiet.json"
USER_RUN = Path("/run/agent-os-user")
SECONDS_QUIET = 120
SECONDS_DRAIN = 60


def managed_process(exe: Path, group: str, t3: Path) -> bool:
    # Match the service as well as the executable. After a live upgrade the
    # worker may still be using its original, immutable release directory.
    prefix = "0::/agentos.slice/"
    if group == prefix + "agent-t3.service" and t3.is_relative_to(BASE / "tools"):
        monitor = t3.parent / "resource-monitor/linux-x64/t3-resource-monitor"
        return exe in (t3, monitor)
    if not exe.is_relative_to(RELEASES):
        return False
    rel = exe.relative_to(RELEASES).parts
    if len(rel) != 3 or not rel[0].isdecimal() or rel[1] != "bin":
        return False
    units = {"aos-worker": "agent-worker.service", "aosd": "agent-console.service"}
    return rel[2] in units and group == prefix + units[rel[2]]


def other_work() -> bool:
    uid = pwd.getpwnam("agent").pw_uid
    t3 = Path("/usr/local/bin/t3").resolve()
    for file in Path("/proc").glob("[0-9]*/status"):
        try:
            if file.stat().st_uid != uid:
                continue
            group = (file.parent / "cgroup").read_text().strip()
            if not managed_process((file.parent / "exe").readlink(), group, t3):
                return True
        except (FileNotFoundError, ProcessLookupError):
            continue
    return False


def shutdown_pending() -> bool:
    return any(Path(p).exists() for p in ["/run/nologin", "/run/systemd/shutdown/scheduled"])


def reason(reboot: bool) -> str | None:
    try:
        if active("agent-desktop.service") or (USER_RUN / "desktop.requested").exists():
            return "A desktop session is open."
        if active("agent-t3-gateway.service"):
            return "A T3 client is connected or just disconnected."
        if (CONFIG / "hold").exists():
            return "Maintenance is on hold."
        if other_work():
            return "A user process or terminal is still running."
        activity = json.loads(run_agent("/usr/local/bin/aos", "activity"))
        if activity["jobs"] != 0:
            return "Jobs are queued or running."
        if activity["turns"] != 0 or activity["sessions"] != 0:
            return "T3 has unfinished work."
        if reboot:
            if shutdown_pending():
                return "System shutdown is already in progress."
            sessions = subprocess.run(
                ["loginctl", "list-sessions", "--no-legend", "--no-pager"],
                capture_output=True,
                timeout=5,
                check=True,
            )
            if sessions.stdout.strip():
                return "An interactive login is active."
            if active("apt-daily-upgrade.service") or active("apt-daily.service"):
                return "Package maintenance is running."
    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
        return "Cannot verify agent or host activity."
    return None


def decide(state: dict, boot: str, clock: float, block: str | None) -> tuple[dict, str]:
    # Use boot-relative time. A reboot or a monitoring gap restarts the quiet
    # period. Wall clock corrections must never turn seconds into minutes.
    if block:
        return {}, "blocked"
    if (
        state.get("boot") != boot
        or clock < state.get("last", clock)
        or clock - state.get("last", clock) > 65
    ):
        state = {"boot": boot, "since": clock}
    state = dict(state, last=clock)
    if clock - state["since"] < SECONDS_QUIET:
        return state, "quiet"
    if "drain" not in state:
        state["drain"] = clock
    return state, "ready" if clock - state["drain"] >= SECONDS_DRAIN else "drain"


def reset() -> None:
    clear(DRAIN)
    clear(QUIET)


def permitted(reboot: bool) -> bool:
    why = reason(reboot)
    now = time.monotonic()
    state, phase = decide(load(QUIET), BOOT.read_text(), now, why)
    if phase == "blocked":
        reset()
        report("Waiting for idle", why or "Activity unknown.")
        return False
    save(QUIET, state)
    if phase == "quiet":
        clear(DRAIN)
        report("Checking idle", "Waiting for two minutes without active work.")
        return False
    if not DRAIN.exists():
        save(DRAIN, {}, 0o644)
    if phase == "drain":
        action = "Reboot" if reboot else "Update"
        report(
            "Draining",
            f"{action} in about {max(1, int(60 - now + state['drain']))} seconds if the machine remains idle.",
        )
        return False
    return True


def needs_reboot() -> bool:
    if not (CONFIG / "reboot-enabled").is_file():
        return False
    if REBOOT.exists() and load(REBOOT)["boot"] != BOOT.read_text():
        clear(REBOOT)
    return REBOOT.exists() or Path("/run/reboot-required").is_file()
