"""Resolve only the workstation package list against signed Ubuntu indexes."""

from __future__ import annotations

import hashlib
import os
import re
import shutil
import stat
import subprocess
from pathlib import Path

CACHE = Path("/var/cache/agent-os-sdk")
SUITES = {"noble", "noble-updates", "noble-security"}
MIN_FREE = 3 * 1024**3


def names(slot: Path) -> list[str]:
    items = (slot / "os/native/development.txt").read_text().splitlines()
    if (
        not items
        or len(items) > 256
        or any(not re.fullmatch(r"[a-z0-9][a-z0-9+.-]+", name) for name in items)
    ):
        raise ValueError("invalid development package list")
    return sorted(set(items))


def installed(profile: list[str]) -> dict[str, str]:
    result = subprocess.run(
        ["/usr/bin/dpkg-query", "-W", "-f=${Package} ${db:Status-Status} ${Version}\n", *profile],
        capture_output=True,
        timeout=15,
        check=False,
        text=True,
    )
    # dpkg-query returns 1 for a fresh machine with missing packages.
    if result.returncode not in (0, 1):
        raise RuntimeError("could not read installed package versions")
    found = {}
    for line in result.stdout.splitlines():
        name, state, version = line.split(" ", 2)
        if state == "installed":
            found[name] = version
    return found


def apt_operation(folder: Path, targets: list[str], mode: str) -> str:
    if mode not in ("--simulate", "--download-only", "--no-download") or not targets:
        raise ValueError("invalid apt operation")
    env = dict(
        os.environ,
        LC_ALL="C",
        DEBIAN_FRONTEND="noninteractive",
        NEEDRESTART_MODE="l",
        APT_LISTCHANGES_FRONTEND="none",
    )
    result = subprocess.run(
        [
            "/usr/bin/apt-get",
            "-q",
            "-y",
            "--no-install-recommends",
            "--no-remove",
            mode,
            "-o",
            "Acquire::Retries=2",
            "-o",
            "DPkg::Lock::Timeout=10",
            "-o",
            "APT::Get::AllowUnauthenticated=false",
            "-o",
            "APT::Get::AutomaticRemove=false",
            "-o",
            f"Dir::Cache::archives={folder}",
            "install",
            *targets,
        ],
        check=True,
        env=env,
        timeout=900 if mode == "--download-only" else 360,
        text=True,
        stdout=subprocess.PIPE if mode == "--simulate" else None,
    )
    return result.stdout or ""


def transaction(simulation: str) -> dict[str, str]:
    versions = {}
    configured = set()
    for line in simulation.splitlines():
        if line.startswith(("Remv ", "Purg ")):
            raise ValueError("refusing package removals")
        if line.startswith("Inst "):
            match = re.match(r"Inst (\S+) (?:\[[^\]]+\] )?\((\S+)", line)
            if not match or match[1] in versions:
                raise ValueError("unrecognized apt transaction")
            versions[match[1]] = match[2]
        if line.startswith("Conf "):
            configured.add(line.split()[1])
    if not versions or configured != versions.keys():
        raise ValueError("incomplete or unrelated package transaction")
    return versions


def trusted(candidate) -> bool:
    # Ignore the synthetic local 'now' origin. Reject ambiguous third-party copies.
    sources = [o for o in candidate.origins if o.archive != "now"]
    return bool(sources) and all(
        o.trusted and o.origin == "Ubuntu" and o.archive in SUITES for o in sources
    )


def plan(profile: list[str], folder: Path, *, upgrades: bool) -> dict:
    import apt
    import apt_pkg

    result = {"targets": [], "held": [], "versions": {}, "hashes": {}, "bytes": 0}
    with apt.Cache() as cache:
        if cache.broken_count or cache.dpkg_journal_dirty:
            raise RuntimeError("existing package repair required")
        for name in profile:
            package = cache[name]
            if package.is_installed and (not upgrades or not package.is_upgradable):
                continue
            if package._pkg.selected_state == apt_pkg.SELSTATE_HOLD and package.is_installed:
                result["held"].append(name)
                continue
            if not package.candidate or not trusted(package.candidate):
                raise ValueError(f"{name} has no trusted Ubuntu candidate")
            result["targets"].append(f"{name}={package.candidate.version}")
        if not result["targets"]:
            return result
        versions = transaction(apt_operation(folder, result["targets"], "--simulate"))
        for name, version in versions.items():
            package = cache[name]
            candidate = package.candidate
            if (
                not candidate
                or candidate.version != version
                or not trusted(candidate)
                or package._pkg.selected_state == apt_pkg.SELSTATE_HOLD
                or (package.is_installed and not package.is_upgradable)
            ):
                raise ValueError(f"unapproved package change for {name}")
            digest = candidate.record["SHA256"]
            if not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError("no trusted package digest")
            result["hashes"][name] = digest
            result["bytes"] += candidate.size + candidate.installed_size
        result["versions"] = versions
    return result


def verify(folder: Path, plan: dict) -> None:
    digests = []
    for package in folder.glob("*.deb"):
        info = package.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o022:
            raise ValueError("unsafe cached package")
        with package.open("rb") as file:
            digests.append(hashlib.file_digest(file, "sha256").hexdigest())
    if sorted(digests) != sorted(plan["hashes"].values()):
        raise ValueError("cached packages differ from signed Ubuntu indexes")


def reserve(folder: Path, data: dict) -> None:
    if min(shutil.disk_usage(p).free for p in (folder, "/usr")) < data["bytes"] + MIN_FREE:
        raise OSError("insufficient free disk reserve for language packages")


def prepare(profile: list[str], folder: Path, *, upgrades: bool) -> dict:
    folder.mkdir(mode=0o755, parents=True, exist_ok=True)
    data = plan(profile, folder, upgrades=upgrades)
    for old in folder.glob("*.deb"):
        old.unlink()
    if data["targets"]:
        reserve(folder, data)
        apt_operation(folder, data["targets"], "--download-only")
        verify(folder, data)
    return data


def apply(profile: list[str], folder: Path, data: dict, *, upgrades: bool) -> None:
    if not data["targets"] or plan(profile, folder, upgrades=upgrades) != data:
        raise ValueError("installed packages or Ubuntu candidates changed after staging")
    reserve(folder, data)
    verify(folder, data)
    apt_operation(folder, data["targets"], "--no-download")
    actual = installed(profile)
    if actual.keys() != set(profile):
        raise RuntimeError("incomplete development package profile")
    for item in data["targets"]:
        name, version = item.split("=", 1)
        if actual[name] != version:
            raise RuntimeError(f"unexpected installed version of {name}")
    for old in folder.glob("*.deb"):
        old.unlink()
