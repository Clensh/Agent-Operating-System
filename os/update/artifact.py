"""Verify the detached signature before trusting release metadata or URLs."""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
import tarfile
import tempfile
import time
from contextlib import contextmanager, nullcontext
from pathlib import Path, PurePosixPath

from common import CHANNEL, TRUST

REPOSITORY = "Clensh/Agent-Operating-System"
RELEASES_URL = f"https://github.com/{REPOSITORY}/releases"
BUNDLE = "agent-os-linux-x86_64.tar.gz"
MANIFEST = "agent-os.json"
SIGNATURE = f"{MANIFEST}.sig"
SIGNED = "agent-os.signed"
MAX_MANIFEST = 16384
MAX_SIGNATURE = 4096
MAX_SIGNED = MAX_MANIFEST + MAX_SIGNATURE
SIGNATURE_HEADER = b"-----BEGIN SSH SIGNATURE-----\n"
SIGNATURE_BODY = re.compile(rb"[A-Za-z0-9+/=\n]+\n-----END SSH SIGNATURE-----\n")
MAX_SIZE = 64 * 1024 * 1024
MINUTE = 60
MAX_LIFETIME = 120 * 24 * 3600


def fetch(url: str, path: Path, limit: int) -> None:
    if not url.startswith("https://") or not 1 <= limit <= 1_500_000_000:
        raise ValueError("invalid download parameters")
    duration = 20 if limit <= MAX_SIGNED else 450 if limit > 400_000_000 else 180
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


def split_signed(packet: bytes) -> tuple[bytes, bytes]:
    """Separate the original signed bytes without decoding untrusted JSON."""
    body, header, armor = packet.partition(SIGNATURE_HEADER)
    if (
        not header
        or not body.endswith(b"\n")
        or len(body) > MAX_MANIFEST
        or len(header) + len(armor) > MAX_SIGNATURE
        or not SIGNATURE_BODY.fullmatch(armor)
    ):
        raise ValueError("invalid signed release framing")
    return body, header + armor


def fetch_signed(prefix: str, directory: Path, trust: Path = TRUST) -> dict:
    """Download one coherent proposal into a fresh private staging directory."""
    packet = directory / SIGNED
    fetch(f"{prefix}/{SIGNED}", packet, MAX_SIGNED)
    body, signature = split_signed(read_metadata(packet, MAX_SIGNED))
    return authenticate(body, signature, trust)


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


@contextmanager
def regular_file(path: Path):
    # Refuse special files before opening. If the name is exchanged,
    # never follow a link, wait for a FIFO writer or trust the earlier stat.
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError("expected a regular file")
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY
    with os.fdopen(os.open(path, flags), "rb") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("expected a regular file")
        yield stream


def read_metadata(path: Path, limit: int) -> bytes:
    with regular_file(path) as file:
        data = file.read(limit + 1)
    if len(data) > limit:
        raise ValueError("oversized release metadata")
    return data


def verify(directory: Path, trust: Path = TRUST) -> dict:
    body = read_metadata(directory / MANIFEST, MAX_MANIFEST)
    signature = read_metadata(directory / SIGNATURE, MAX_SIGNATURE)
    try:
        packet = read_metadata(directory / SIGNED, MAX_SIGNED)
    except FileNotFoundError:
        pass  # Detached files alone are sufficient for older offline releases.
    else:
        if split_signed(packet) != (body, signature):
            raise ValueError("release metadata files disagree")
    return authenticate(body, signature, trust)


def authenticate(body: bytes, signature: bytes, trust: Path) -> dict:
    # ssh-keygen reads the signed document from stdin and needs a path to
    # the signature. Give it only the bounded bytes we have already read.
    with tempfile.NamedTemporaryFile() as sig:
        sig.write(signature)
        sig.flush()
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
                sig.name,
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
    digest = hashlib.sha256()
    with regular_file(file) as stream, snapshot.open("xb") if snapshot else nullcontext() as copy:
        if os.fstat(stream.fileno()).st_size != size:
            raise ValueError("bundle length mismatch")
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
