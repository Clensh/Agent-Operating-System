"""Stage pinned providers and workspace tools. Only the operator's signed manifest supplies URLs."""

from __future__ import annotations

import base64
import hashlib
import os
import re
import tarfile
from pathlib import Path

from artifact import fetch
from integrity import TreeStamp, fingerprint

PROVIDERS = {"codex", "claude", "t3"}
NODES = {"node", "node24"}
SUPPORT = NODES | {"gh", "git-lfs", "novnc", "uv", "tsc", "pnpm", "yarn", "esbuild", "swift", "zig"}
COMPANIONS = {
    "node": {name: f"lib/node_modules/npm/bin/{name}-cli.js" for name in ("npm", "npx")},
    "uv": {"uvx": "uvx"},
    "swift": {name: f"usr/bin/{name}" for name in ("swiftc", "swift-format", "sourcekit-lsp")},
}
MAX_EXPANDED = 950 * 1024 * 1024
XZ = NODES | {"zig"}


def tree_digest(name: str, root: Path, stamp: TreeStamp | None = None) -> str:
    return fingerprint(root, internal_links=name in {"swift", "node24"}, stamp=stamp)


def verify(file: Path, spec: dict) -> None:
    algo = "sha256" if "sha256" in spec else "sha512"
    with file.open("rb") as fp:
        digest = hashlib.file_digest(fp, algo).digest()
    actual = digest.hex() if algo == "sha256" else base64.b64encode(digest).decode()
    if actual != spec[algo]:
        raise ValueError(f"{file.name} does not match the pinned digest")


def unpack(file: Path, destination: Path, name: str) -> None:
    destination = destination.resolve(strict=True)
    links = []
    maximum = 4_500_000_000 if name == "swift" else MAX_EXPANDED
    with tarfile.open(file, "r:xz" if name in XZ else "r:gz") as archive:
        seen = set()
        total = count = 0
        prefix = None
        for member in archive:
            count += 1
            total += member.size
            path = Path(member.name)
            if (
                count > 30000
                or member.size < 0
                or total > maximum
                or len(path.parts) > 48
                or path in seen
                or path.is_absolute()
                or ".." in path.parts
                or not path.parts
            ):
                raise ValueError("unexpected archive member")
            seen.add(path)
            prefix = prefix or path.parts[0]
            if path.parts[0] != prefix:
                raise ValueError("inconsistent vendor package layout")
            relative = Path(*path.parts[1:])
            if name == "swift" and member.issym() and relative.parts:
                # Swift selects its subcommand by argv[0]. Create its aliases
                # only after extraction, so no archive writes through a link.
                target = Path(member.linkname)
                normalized = Path(os.path.normpath(relative.parent / target))
                if (
                    target.is_absolute()
                    or not target.parts
                    or ".." in normalized.parts
                    or relative.parts[0] == ".digest"
                    or len(links) >= 128
                ):
                    raise ValueError("unsafe tool alias")
                links.append((destination / relative, target))
                continue
            if name in NODES and member.issym():
                # Omit only the known vendor aliases. Build npm and npx
                # from fixed targets after every regular file is in place.
                script = COMPANIONS["node"].get(relative.name)
                if name == "node24" and relative.name == "corepack":
                    script = "lib/node_modules/corepack/dist/corepack.js"
                if script and relative.parent == Path("bin") and member.linkname == "../" + script:
                    continue
            if not (member.isfile() or member.isdir()):
                raise ValueError("unexpected archive member")
            if len(path.parts) == 1:
                if not member.isdir():
                    raise ValueError("unexpected archive root")
                continue
            if relative.parts[0] == ".digest":
                raise ValueError("reserved archive entry")
            member.name = str(relative)
            member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
            archive.extract(member, destination, filter="data")
    for alias, target in links:
        if not alias.parent.is_dir() or alias.parent.resolve() != alias.parent.absolute():
            raise ValueError("unexpected tool alias parent")
        alias.symlink_to(target)
    for alias, _ in links:
        if not alias.resolve(strict=True).is_relative_to(destination.resolve()):
            raise ValueError("external tool alias")


def validate(name: str, spec: dict) -> Path:
    if name not in PROVIDERS | SUPPORT or not re.fullmatch(
        r"[0-9]+\.[0-9]+\.[0-9]+", spec["version"]
    ):
        raise ValueError("only pinned stable versions accepted")
    entry = Path(spec["entry"])
    if entry.is_absolute() or ".." in entry.parts or not entry.parts or entry.name == ".digest":
        raise ValueError("invalid binary path")
    return entry


def extract(name: str, spec: dict, folder: Path, cache: Path | None) -> str:
    """Return a content digest derived from a fresh verified archive only."""
    entry = validate(name, spec)
    suffix = "tar.xz" if name in XZ else "tgz"
    bundle = (cache or folder) / f"{name}.{suffix}"
    if not cache:
        fetch(spec["url"], bundle, 1_500_000_000 if name == "swift" else 400_000_000)
    verify(bundle, spec)
    dest = folder / "stage"
    dest.mkdir(mode=0o755)
    unpack(bundle, dest, name)
    (dest / entry).chmod(0o644 if name == "novnc" else 0o755)
    for companion in COMPANIONS.get(name, {}).values():
        (dest / companion).chmod(0o755)
    if name == "node24":
        # The alternate runtime owns its whole PATH prefix. The default
        # npm and npx links remain attached to the primary Node release.
        for command, script in COMPANIONS["node"].items():
            (dest / script).chmod(0o755)
            (dest / "bin" / command).symlink_to("../" + script)
    marker = dest / ".digest"
    marker.write_text(spec.get("sha256") or spec["sha512"])
    marker.chmod(0o644)
    return tree_digest(name, dest)
