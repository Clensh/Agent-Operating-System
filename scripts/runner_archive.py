"""Reproducible release archives and the exact portable runner layout."""
import gzip
import io
import tarfile
from pathlib import Path

MACHINES = {"x86_64": 62, "aarch64": 183}
LIMIT = 16 * 1024 * 1024
COMMAND = "bin/aos"
SDK = "os/runtime/ci/"
LIBRARIES = ("libaos_bytes.so.1", "libaos_json.so.1", "bytes.node", "checks.node")
FILES = (COMMAND, *(SDK + name for name in (
    *LIBRARIES, "aos_bytes.o", "bytes.wasm",
    "aos_bytes.h", "aos_json.h", "aos_records.h",
    "aos_checks.py", "aos_bytes.py", "aos_checks.d.cts", "aos_bytes.d.cts",
    "aos_checks.cjs", "aos_bytes.cjs", "byte-kernel.cjs", "byte-callback.cjs", "preload.cjs",
)))


def write(source: Path, bundle: Path, members=None) -> None:
    paths = source.rglob("*") if members is None else (source / name for name in members)
    with (
        bundle.open("xb") as raw,
        gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as zipped,
        tarfile.open(fileobj=zipped, mode="w", format=tarfile.USTAR_FORMAT) as tar,
    ):
        for path in sorted(paths):
            if path.is_symlink() or not (path.is_dir() or path.is_file()):
                raise ValueError(f"unsupported release entry {path.name}")
            if path.is_dir():
                continue
            info = tar.gettarinfo(str(path), str(path.relative_to(source)))
            info.uid = info.gid = info.mtime = 0
            info.uname = info.gname = ""
            info.mode = 0o755 if info.mode & 0o111 else 0o644
            with path.open("rb") as stream:
                tar.addfile(info, stream)


def check_elf(data: bytes, arch: str, kinds=(2, 3)) -> None:
    if (
        not 64 <= len(data) <= LIMIT
        or data[:7] != b"\x7fELF\x02\x01\x01"
        or int.from_bytes(data[16:18], "little") not in kinds
        or int.from_bytes(data[18:20], "little") != MACHINES[arch]
    ):
        raise ValueError("unexpected ELF type or architecture")


def runner(bundle: Path, arch: str) -> dict[str, bytes]:
    """Accept only the CLI and its adapters. Bound both input and decoded data."""
    with gzip.open(bundle, "rb") as stream:
        raw = stream.read(LIMIT + 1)
    if len(raw) > LIMIT:
        raise ValueError("oversized command archive")
    files = {}
    remaining = LIMIT
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        for entry in tar:
            if (
                entry.name not in FILES or entry.name in files
                or entry.type != tarfile.REGTYPE or entry.issparse()
                or not 1 <= entry.size <= remaining
            ):
                raise ValueError("invalid command archive entry")
            with tar.extractfile(entry) as stream:
                files[entry.name] = stream.read(entry.size)
            remaining -= entry.size
    if files.keys() != set(FILES):
        raise ValueError("incomplete command archive")
    check_elf(files[COMMAND], arch)
    check_elf(files[SDK + "aos_bytes.o"], arch, (1,))
    for name in LIBRARIES:
        check_elf(files[SDK + name], arch, (3,))
    return files
