"""One deterministic content check for release slots and unpacked SDK tools."""

import hashlib
import json
import os
import stat
from pathlib import Path


def fingerprint(root: Path, *, internal_links: bool = False) -> str:
    """Bind the whole tree including executable bits and empty directories.

    Never skip unreadable subtrees. An empty tree must differ from a failed
    walk. The updater runs as root, offline verification as the bundle owner.
    """
    digest = hashlib.sha256()
    owner = os.geteuid()

    def visit(path: Path) -> None:
        info = path.lstat()
        mode = info.st_mode
        if info.st_uid != owner:
            raise ValueError("unexpected owner or unsafe release permissions")
        if internal_links and path != root and stat.S_ISLNK(mode):
            target = path.readlink()
            if target.is_absolute() or not path.resolve(strict=True).is_relative_to(root.resolve()):
                raise ValueError("external tool link")
            record = [path.relative_to(root).as_posix(), "link", str(target)]
            digest.update(json.dumps(record, separators=(",", ":")).encode())
            return
        if mode & 0o7022:
            raise ValueError("unexpected owner or unsafe release permissions")
        directory = stat.S_ISDIR(mode)
        if directory:
            content = None
        elif stat.S_ISREG(mode) and info.st_nlink == 1 and path != root:
            with path.open("rb") as stream:
                content = hashlib.file_digest(stream, "sha256").hexdigest()
        else:
            raise ValueError("unexpected release file type or link")
        if path != root:
            record = [path.relative_to(root).as_posix(), stat.S_IMODE(mode), content]
            digest.update(json.dumps(record, separators=(",", ":")).encode())
        if directory:
            for child in sorted(path.iterdir()):
                visit(child)

    visit(root)
    return digest.hexdigest()
