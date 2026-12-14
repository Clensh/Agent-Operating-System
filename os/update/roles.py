"""One atomic choice shared by systemd, the updater, the worker and the console."""

import os

from common import CONFIG, atomic, sync_dir

MODES = {"agents": ("agents",), "ci": ("ci",), "both": ("agents", "ci")}
LINK = CONFIG / "mode"


def select(name: str) -> None:
    if name not in MODES:
        raise ValueError("invalid operating mode")
    pending = CONFIG / ".mode.next"
    pending.unlink(missing_ok=True)
    pending.symlink_to("modes/" + name)
    os.replace(pending, LINK)
    sync_dir(CONFIG)


def current() -> str:
    try:
        target = os.readlink(LINK)
    except FileNotFoundError:
        # Only the bootstrap manager and releases before 0.6 lack a selector.
        if not (CONFIG / "modes").exists():
            return "both"
        raise
    for name, flags in MODES.items():
        if target == "modes/" + name:
            if {entry.name for entry in LINK.iterdir() if entry.is_file()} != set(
                flags
            ):
                raise ValueError("inconsistent operating mode")
            return name
    raise ValueError("invalid operating mode selector")


def enabled(role: str) -> bool:
    return role in MODES[current()]


def provision(initial: str | None = None) -> None:
    if initial is not None and LINK.is_symlink() and current() != initial:
        raise ValueError("an installed mode must be changed through agent-mode")
    for name, flags in MODES.items():
        directory = CONFIG / "modes" / name
        directory.mkdir(mode=0o755, parents=True, exist_ok=True)
        for flag in flags:
            if not (directory / flag).is_file():
                atomic(directory / flag, b"", 0o644)
    sync_dir(CONFIG / "modes")
    if not LINK.exists() and not LINK.is_symlink():
        select(initial or "both")
    current()
