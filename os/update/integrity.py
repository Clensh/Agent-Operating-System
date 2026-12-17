"""One deterministic content check for release slots and unpacked SDK tools."""

import hashlib
import json
import os
import stat
import struct
from contextlib import contextmanager
from pathlib import Path


def _identity(st: os.stat_result) -> tuple:
    # Reading alone can change atime. Do not compare it or trust size alone.
    return (
        st.st_dev, st.st_ino, st.st_mode, st.st_uid, st.st_gid, st.st_nlink,
        st.st_size, st.st_mtime_ns, st.st_ctime_ns,
    )


@contextmanager
def regular_file(path: Path | str, info: os.stat_result | None = None, *, buffering=-1):
    """Use the same file for the permission check and the complete read."""
    info = info if info is not None else os.lstat(path)
    if not stat.S_ISREG(info.st_mode):
        raise ValueError("expected a regular file")
    # Refuse a replacement link or pipe before it can redirect or block a read.
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY
    expected = _identity(info)
    with os.fdopen(os.open(path, flags), "rb", buffering=buffering) as stream:
        if _identity(os.fstat(stream.fileno())) != expected:
            raise ValueError("file changed before verification")
        yield stream
        if _identity(os.lstat(path)) != expected:
            raise ValueError("file changed during verification")


def _hash(path: str, info: os.stat_result, buffer: memoryview) -> str:
    digest = hashlib.sha256()
    remaining = info.st_size
    with regular_file(path, info, buffering=0) as stream:
        while remaining:
            size = stream.readinto(buffer)
            if not size or size > remaining:
                raise ValueError("file size changed during verification")
            digest.update(buffer[:size])
            remaining -= size
    return digest.hexdigest()


def _nodes(root: Path):
    # Pre-order, byte-for-byte identical to the release fingerprint order.
    def walk(path, relative, info):
        yield path, relative, info
        if stat.S_ISDIR(info.st_mode):
            with os.scandir(path) as entries:
                children = sorted(entries, key=lambda e: e.name)
            prefix = relative + "/" if relative else ""
            for child in children:
                yield from walk(child.path, prefix + child.name, child.stat(follow_symlinks=False))

    return walk(os.fspath(root), "", root.lstat())


class TreeStamp:
    """Bind the metadata observed during a full hash to the brief switch window."""

    def __init__(self) -> None:
        self._digest = hashlib.sha256()

    def add(self, name: str, info: os.stat_result) -> None:
        self._digest.update(os.fsencode(name))
        self._digest.update(struct.pack("!x7Q2q", *_identity(info)))

    def check(self, root: Path) -> None:
        current = TreeStamp()
        for _, name, info in _nodes(root):
            current.add(name, info)
        if current._digest.digest() != self._digest.digest():
            raise ValueError("tool installation changed since verification")


def fingerprint(
    root: Path, *, internal_links: bool = False, stamp: TreeStamp | None = None
) -> str:
    """Bind the whole tree including executable bits and empty directories.

    Never skip unreadable subtrees. An empty tree must differ from a failed
    walk. The updater runs as root, offline verification as the bundle owner.
    """
    digest = hashlib.sha256()
    owner = os.geteuid()
    encode = json.JSONEncoder(separators=(",", ":")).encode
    # Allocate one window per verification, not one per header or source file.
    window = memoryview(bytearray(256 * 1024))
    resolved_root = root.resolve() if internal_links else None

    for path, relative, info in _nodes(root):
        if stamp is not None:
            stamp.add(relative, info)
        mode = info.st_mode
        if info.st_uid != owner:
            raise ValueError("unexpected owner or unsafe release permissions")
        if internal_links and relative and stat.S_ISLNK(mode):
            link = Path(path)
            target = link.readlink()
            if target.is_absolute() or not link.resolve(strict=True).is_relative_to(resolved_root):
                raise ValueError("external tool link")
            digest.update(encode([relative, "link", str(target)]).encode())
            continue
        if mode & 0o7022:
            raise ValueError("unexpected owner or unsafe release permissions")
        directory = stat.S_ISDIR(mode)
        if directory:
            content = None
        elif stat.S_ISREG(mode) and info.st_nlink == 1 and relative:
            content = _hash(path, info, window)
        else:
            raise ValueError("unexpected release file type or link")
        if relative:
            digest.update(encode([relative, stat.S_IMODE(mode), content]).encode())
    return digest.hexdigest()
