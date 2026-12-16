"""Integrity of unpacked releases and bounded retention of inactive versions."""

from __future__ import annotations

import re
import shutil
from pathlib import Path

from common import BASE, RELEASES, load
from integrity import fingerprint

__all__ = ["fingerprint", "in_use", "prune"]


def in_use() -> set[Path]:
    """A live console upgrade can leave a worker pinned to an earlier slot."""
    busy = set()
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            path = exe.readlink()
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        if path.is_relative_to(BASE):
            busy.update(path.parents)
    return busy


def prune(
    current: int, previous: int | None, releases: Path = RELEASES, tools: Path = BASE / "tools"
) -> None:
    """Delete only old, recognized slots. Leave other host files alone."""
    if previous is None:
        return
    keep = in_use()
    keep.update(releases / str(n) for n in (current, previous))
    candidates = []
    known_tools = set()
    for slot in releases.iterdir():
        if slot.is_symlink() or not slot.name.isdecimal() or not slot.is_dir():
            continue
        if load(slot / "metadata.json").get("sequence") != int(slot.name):
            continue
        pins = load(slot / "os/providers.json") | load(slot / "os/runtime/tools.json")
        versions = {
            tools / f"{name}-{pin['version']}"
            for name, pin in pins.items()
            if name
            in {
                "t3",
                "codex",
                "claude",
                "gh",
                "git-lfs",
                "uv",
                "novnc",
                "node",
                "node24",
                "tsc",
                "pnpm",
                "yarn",
                "esbuild",
                "zig",
                "swift",
            }
            and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", pin["version"])
        }
        if slot in keep or int(slot.name) >= previous:
            keep.update(versions)
        else:
            candidates.append(slot)
            known_tools.update(versions)
    for version in known_tools - keep:
        if not version.is_symlink() and (version / ".digest").is_file():
            shutil.rmtree(version)
    for slot in candidates:
        shutil.rmtree(slot)
