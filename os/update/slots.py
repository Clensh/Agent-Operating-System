"""Integrity of unpacked releases and bounded retention of inactive versions."""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import stat
from pathlib import Path

from common import BASE, RELEASES, load


def fingerprint(slot: Path) -> str:
    """Bind names, modes and contents to the result of verified extraction."""
    digest = hashlib.sha256()
    for path in sorted(slot.rglob("*")):
        mode = path.lstat().st_mode
        if stat.S_ISDIR(mode):
            continue
        if not stat.S_ISREG(mode) or mode & 0o022:
            raise ValueError("unexpected file type or writable release file")
        with path.open("rb") as stream:
            sha = hashlib.file_digest(stream, "sha256").hexdigest()
        record = [str(path.relative_to(slot)), stat.S_IMODE(mode), sha]
        digest.update(json.dumps(record, separators=(",", ":")).encode())
    return digest.hexdigest()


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
            if name in {"t3", "codex", "claude", "gh", "git-lfs", "uv", "novnc", "node"}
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
