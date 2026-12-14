"""Stage pinned providers and workspace tools. Only the operator's signed manifest supplies URLs."""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

PROVIDERS = {"codex", "claude", "t3"}
SUPPORT = {"gh", "git-lfs", "novnc", "uv"}
MAX_EXPANDED = 950 * 1024 * 1024


def verify(file: Path, spec: dict) -> None:
    algo = "sha256" if "sha256" in spec else "sha512"
    with file.open("rb") as fp:
        digest = hashlib.file_digest(fp, algo).digest()
    actual = digest.hex() if algo == "sha256" else base64.b64encode(digest).decode()
    if actual != spec[algo]:
        raise ValueError(f"{file.name} does not match the pinned digest")


def unpack(file: Path, destination: Path) -> None:
    with tarfile.open(file, "r:gz") as archive:
        total = count = 0
        prefix = None
        for member in archive:
            count += 1
            total += member.size
            path = Path(member.name)
            if (
                count > 30000
                or total > MAX_EXPANDED
                or path.is_absolute()
                or ".." in path.parts
                or not path.parts
                or not (member.isfile() or member.isdir())
            ):
                raise ValueError("unexpected archive member")
            prefix = prefix or path.parts[0]
            if path.parts[0] != prefix:
                raise ValueError("inconsistent vendor package layout")
            if len(path.parts) == 1:
                continue
            member.name = str(Path(*path.parts[1:]))
            member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
            archive.extract(member, destination, filter="data")


def stage(name: str, spec: dict, tools: Path, cache: Path | None) -> Path:
    version = spec["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("only pinned stable versions accepted")
    target = tools / f"{name}-{version}"
    entry = Path(spec["entry"])
    if entry.is_absolute() or ".." in entry.parts:
        raise ValueError("invalid binary path")
    digest = spec.get("sha256") or spec["sha512"]
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=tools) as folder:
            bundle = Path(folder) / "download.tgz"
            if cache:
                bundle = cache / f"{name}.tgz"
            else:
                subprocess.run(
                    [
                        "curl",
                        "--disable",
                        "--proto",
                        "=https",
                        "--proto-redir",
                        "=https",
                        "-fsSL",
                        "--max-filesize",
                        "400000000",
                        "--retry",
                        "2",
                        "--max-time",
                        "180",
                        "--output",
                        str(bundle),
                        spec["url"],
                    ],
                    check=True,
                )
            verify(bundle, spec)
            tmp = Path(folder) / "stage"
            tmp.mkdir(mode=0o755)
            unpack(bundle, tmp)
            (tmp / entry).chmod(0o644 if name == "novnc" else 0o755)
            if name == "uv":
                (tmp / "uvx").chmod(0o755)
            (tmp / ".digest").write_text(digest)
            tmp.rename(target)
    if (target / ".digest").read_text() != digest or not (target / entry).is_file():
        raise ValueError(f"{name} already installed with different contents")
    if name == "uv" and not (target / "uvx").is_file():
        raise ValueError("uv installation is missing uvx")
    return target / entry


def prepare(manifest: Path, root: Path, cache: Path | None = None) -> dict[str, Path]:
    specs = json.loads(manifest.read_bytes())
    support = json.loads((manifest.parent / "runtime/tools.json").read_bytes())
    if set(specs) != PROVIDERS or set(support) != SUPPORT:
        raise ValueError("unexpected tool set")
    specs.update(support)
    tools = root / "opt/agent-os/tools"
    tools.mkdir(mode=0o755, parents=True, exist_ok=True)
    return {n: stage(n, specs[n], tools, cache) for n in sorted(specs)}


def provision(manifest: Path, root: Path, cache: Path | None) -> None:
    links = prepare(manifest, root, cache)
    sdk = root / "opt/agent-os/sdk"
    (sdk / "bin").mkdir(mode=0o755, parents=True, exist_ok=True)
    links["uvx"] = links["uv"].with_name("uvx")
    assets = links.pop("novnc").parent.parent
    targets = {sdk / "novnc": assets}
    for name, binary in links.items():
        folder = root / "usr/local/bin" if name in PROVIDERS else sdk / "bin"
        targets[folder / name] = binary
    # Check for conflicts before changing any link. Replaying a previous
    # manifest must also work if power failed halfway through the switch.
    for link in targets:
        if (link.exists() or link.is_symlink()) and (
            not link.is_symlink() or not link.readlink().is_relative_to("/opt/agent-os/tools")
        ):
            raise ValueError(f"{link.name} already installed outside Agent OS")
    for link, target in targets.items():
        tmp = link.with_name(f".{link.name}.new")
        tmp.unlink(missing_ok=True)
        tmp.symlink_to("/" + str(target.relative_to(root)))
        os.replace(tmp, link)
    dest = root / "etc/agent-os/providers.json"
    shutil.copyfile(manifest, dest.with_suffix(".new"))
    os.replace(dest.with_suffix(".new"), dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--root", type=Path, default=Path("/"))
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()
    os.umask(0o022)
    if args.prepare_only:
        prepare(args.manifest, args.root, args.cache)
    else:
        provision(args.manifest, args.root, args.cache)
