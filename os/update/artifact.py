"""Verify the detached signature before trusting release metadata or URLs."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import tarfile
import time
from contextlib import nullcontext
from pathlib import Path, PurePosixPath

from common import CHANNEL, TRUST

REPOSITORY = "Clensh/Agent-Operating-System"
RELEASES_URL = f"https://github.com/{REPOSITORY}/releases"
BUNDLE = "agent-os-linux-x86_64.tar.gz"
MANIFEST = "agent-os.json"
SIGNATURE = f"{MANIFEST}.sig"
MAX_SIZE = 64 * 1024 * 1024
MINUTE = 60
MAX_LIFETIME = 120 * 24 * 3600


def fetch(url: str, path: Path, limit: int) -> None:
    if not url.startswith("https://") or not 1 <= limit <= 1_500_000_000:
        raise ValueError("invalid download parameters")
    duration = 20 if limit <= 16384 else 450 if limit > 400_000_000 else 180
    subprocess.run(
        [
            "curl",
            "--disable",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "12",
            "--max-time",
            str(duration),
            "--retry",
            "2",
            "--max-filesize",
            str(limit),
            "--output",
            str(path),
            "--",
            url,
        ],
        check=True,
        timeout=duration * 3 + 30,
    )
    if not path.is_file() or path.stat().st_size > limit:
        raise ValueError("unexpected download size")


def validate(meta: dict, now: int) -> None:
    expected = {"schema": 1, "repo": REPOSITORY, "channel": CHANNEL, "target": "linux-x86_64"}
    fields = expected.keys() | {
        "commit",
        "version",
        "sequence",
        "size",
        "sha256",
        "issued",
        "expires",
        "reboot",
    }
    if not isinstance(meta, dict) or set(meta) != fields:
        raise ValueError("unexpected signed metadata fields")
    if any(meta.get(k) != v for k, v in expected.items()) or type(meta["schema"]) is not int:
        raise ValueError("release target mismatch")
    if any(type(meta.get(k)) is not int for k in ("sequence", "size", "issued", "expires")):
        raise ValueError("malformed numeric metadata")
    if not 0 < meta["sequence"] < 2**53 or not 0 < meta["size"] <= MAX_SIZE:
        raise ValueError("bad sequence or release size")
    if (
        meta["issued"] > now + 5 * MINUTE
        or meta["expires"] <= now
        or not 0 < meta["expires"] - meta["issued"] <= MAX_LIFETIME
    ):
        raise ValueError("release metadata is stale or the clock is wrong")
    if type(meta["reboot"]) is not bool:
        raise ValueError("unexpected activation policy")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", meta["version"]):
        raise ValueError("only stable versions can enter this channel")
    for field, length in (("commit", 40), ("sha256", 64)):
        if not re.fullmatch(rf"[0-9a-f]{{{length}}}", meta[field]):
            raise ValueError("malformed release digest")


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate signed metadata field")
    return result


def verify(directory: Path, trust: Path = TRUST) -> dict:
    file = directory / MANIFEST
    sig = directory / SIGNATURE
    if file.stat().st_size > 16384 or sig.stat().st_size > 4096:
        raise ValueError("oversized release metadata")
    body = file.read_bytes()
    subprocess.run(
        [
            "ssh-keygen",
            "-Y",
            "verify",
            "-f",
            str(trust),
            "-I",
            "agent-os",
            "-n",
            "agent-os-v1",
            "-s",
            str(sig),
        ],
        input=body,
        capture_output=True,
        check=True,
        timeout=5,
    )
    meta = json.loads(body, object_pairs_hook=unique_fields)
    validate(meta, int(time.time()))
    return meta


def newer(meta: dict, ledger: dict) -> bool:
    previous = ledger.get("sequence", 0)
    if meta["sequence"] < previous:
        raise ValueError("refusing release rollback")
    if meta["sequence"] == previous:
        if meta != ledger:
            raise ValueError("refusing a different release at the same sequence")
        return False
    return True


def verify_bundle(file: Path, meta: dict, snapshot: Path | None = None) -> Path:
    """Freeze local input while hashing so a later swap cannot change installed bytes.

    Remote downloads already live in a private updater directory. Only operator
    imports need an extra copy. Bound reads even if the source keeps growing.
    """
    size = meta["size"]
    if not file.is_file() or file.stat().st_size != size:
        raise ValueError("bundle length mismatch")
    digest = hashlib.sha256()
    with file.open("rb") as stream, snapshot.open("xb") if snapshot else nullcontext() as copy:
        while size:
            block = stream.read(min(size, 256 * 1024))
            if not block:
                raise ValueError("short release archive")
            size -= len(block)
            digest.update(block)
            if copy:
                copy.write(block)
        if stream.read(1) or digest.hexdigest() != meta["sha256"]:
            raise ValueError("bundle digest mismatch")
    return snapshot or file


def unpack(file: Path, destination: Path) -> None:
    """Our release format has file entries only. Never preserve archive owners."""
    seen = set()
    total = 0
    with tarfile.open(file, "r:gz") as archive:
        for entry in archive:
            path = PurePosixPath(entry.name)
            total += entry.size
            if (
                not entry.isfile()
                or path.is_absolute()
                or ".." in path.parts
                or len(path.parts) < 2
                or path.parts[0] not in {"bin", "web", "os"}
                or path in seen
                or len(seen) >= 1024
                or total > MAX_SIZE * 3
            ):
                raise ValueError("invalid release entry")
            seen.add(path)
            entry.mode = 0o755 if entry.mode & 0o111 else 0o644
            archive.extract(entry, destination, filter="data")
    for path in [
        "bin/aos",
        "bin/aosd",
        "bin/aos-worker",
        "web/index.html",
        "os/runtime/install",
        "os/runtime/providers.py",
        "os/providers.json",
        "os/update/promote",
        "os/update/main.py",
        "os/trust/release-signers",
    ]:
        if PurePosixPath(path) not in seen:
            raise ValueError(f"incomplete release, missing {path}")
