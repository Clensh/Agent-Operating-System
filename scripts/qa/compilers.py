"""Discover stable Linux compilers and authenticate new pin proposals."""

import hashlib
import re
import subprocess
import tempfile
from pathlib import Path

SWIFT_KEY = "52BB7E3DE28A71BE22EC05FFEF80A866B47A981F"
ZIG_KEY = "RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U"


def version(name):
    return tuple(map(int, name.split(".")))


def swift(read):
    releases = read("https://www.swift.org/api/v1/install/releases.json")
    latest = max(
        (
            r
            for r in releases
            if re.fullmatch(r"\d+\.\d+\.\d+", r["name"])
            and any(
                p["name"] == "Ubuntu 24.04" and "x86_64" in p["archs"]
                for p in r.get("platforms", [])
            )
        ),
        key=lambda r: version(r["name"]),
    )
    tag = latest["tag"]
    if not re.fullmatch(r"swift-\d+\.\d+(?:\.\d+)?-RELEASE", tag):
        raise ValueError("unexpected Swift release tag")
    url = f"https://download.swift.org/{tag.lower()}/ubuntu2404/{tag}/{tag}-ubuntu24.04.tar.gz"
    return {"version": latest["name"], "url": url}


def zig(read):
    releases = read("https://ziglang.org/download/index.json")
    latest = max((name for name in releases if re.fullmatch(r"\d+\.\d+\.\d+", name)), key=version)
    release = releases[latest]["x86_64-linux"]
    url = f"https://ziglang.org/download/{latest}/zig-x86_64-linux-{latest}.tar.xz"
    if release["tarball"] != url or not re.fullmatch("[0-9a-f]{64}", release["shasum"]):
        raise ValueError("unexpected Zig release metadata")
    return {"version": latest, "url": url, "sha256": release["shasum"]}


def download(url, dest, limit):
    subprocess.run(
        [
            "curl",
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "450",
            "--max-filesize",
            str(limit),
            "--output",
            str(dest),
            "--",
            url,
        ],
        check=True,
        timeout=465,
    )


def authenticate(name, spec):
    """Only invoked for a new compiler when writing a candidate manifest."""
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        bundle = root / "archive"
        sig = root / "signature"
        base = spec["url"]
        if name == "swift":
            gpg = ["gpg", "--no-options", "--batch", "--homedir", work]
            keys = root / "keys.asc"
            subprocess.run(
                [
                    "curl",
                    "--disable",
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--compressed",
                    "--proto",
                    "=https",
                    "--max-time",
                    "20",
                    "--max-filesize",
                    "131072",
                    "--output",
                    str(keys),
                    "https://www.swift.org/keys/all-keys.asc",
                ],
                check=True,
                timeout=25,
            )
            subprocess.run([*gpg, "--import", keys], check=True, timeout=30, capture_output=True)
            download(base + ".sig", sig, 8192)
            download(base, bundle, 1_500_000_000)
            status = subprocess.check_output(
                [*gpg, "--status-fd", "1", "--verify", sig, bundle], text=True, timeout=90
            ).splitlines()
            valid = [s.split() for s in status if s.startswith("[GNUPG:] VALIDSIG ")]
            if (
                len(valid) != 1
                or SWIFT_KEY not in (valid[0][2], valid[0][-1])
                or any(s.startswith(("[GNUPG:] EXP", "[GNUPG:] REV")) for s in status)
            ):
                raise ValueError("unexpected Swift release signature")
        else:
            download(base + ".minisig", sig, 4096)
            download(base, bundle, 400_000_000)
            subprocess.run(
                ["minisign", "-Vm", bundle, "-x", sig, "-P", ZIG_KEY], check=True, timeout=30
            )
        with bundle.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        if spec.get("sha256", digest) != digest:
            raise ValueError("compiler release and signature disagree")
        spec["sha256"] = digest
