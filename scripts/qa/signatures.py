"""Verify vendor signatures in an isolated keyring on the release machine."""

import hashlib
import json
import subprocess
import tempfile
from pathlib import Path

CLAUDE_KEY = "31DDDE24DDFAB679F42D7BD2BAA929FF1A7ECACE"


def pgp(keys, signature, payload, fingerprint):
    with tempfile.TemporaryDirectory() as work:
        gpg = ["gpg", "--no-options", "--batch", "--homedir", work, "--no-auto-key-retrieve"]
        subprocess.run([*gpg, "--import", keys], check=True, timeout=30, capture_output=True)
        status = subprocess.check_output(
            [*gpg, "--status-fd", "1", "--verify", signature, payload],
            text=True,
            stderr=subprocess.PIPE,
            timeout=90,
        ).splitlines()
    # VALIDSIG reports both the signing key and, for subkeys, its primary.
    valid = [s.split() for s in status if s.startswith("[GNUPG:] VALIDSIG ")]
    errors = ("EXP", "REV", "KEYEXPIRED", "KEYREVOKED", "SIGEXPIRED", "BADSIG", "ERRSIG")
    if (
        len(valid) != 1
        or len(valid[0]) < 11
        or fingerprint not in (valid[0][2], valid[0][-1])
        or any(s.removeprefix("[GNUPG:] ").startswith(errors) for s in status)
    ):
        raise ValueError("unexpected vendor release signature")


def verify_claude(entry: Path, version: str, cache: Path | None, fetch):
    """Match the actual npm executable to Anthropic's signed native manifest."""
    base = f"https://downloads.claude.ai/claude-code-releases/{version}/manifest.json"
    files = [
        ("release.asc", "https://downloads.claude.ai/keys/claude-code.asc", 32768),
        ("manifest.json.sig", base + ".sig", 8192),
        ("manifest.json", base, 65536),
    ]
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        for name, url, limit in files:
            dest = root / name
            if cache is None:
                fetch(url, dest, limit)
            else:
                source = cache / name
                if source.is_symlink() or not source.is_file():
                    raise ValueError(f"missing regular file {name}")
                with source.open("rb") as stream:
                    dest.write_bytes(stream.read(limit + 1))
            if not 0 < dest.stat().st_size <= limit:
                raise ValueError(f"invalid size for {name}")
        manifest = root / "manifest.json"
        pgp(root / "release.asc", root / "manifest.json.sig", manifest, CLAUDE_KEY)
        signed = json.loads(manifest.read_bytes())
    binary = signed["platforms"]["linux-x64"]
    if (
        signed["version"] != version
        or binary["binary"] != "claude"
        or entry.name != "claude"
        or entry.stat().st_size != binary["size"]
    ):
        raise ValueError("unexpected Claude Code platform, version or size")
    with entry.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != binary["checksum"]:
            raise ValueError("Claude Code executable differs from signed release")
