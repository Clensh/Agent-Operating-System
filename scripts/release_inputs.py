"""Tie both CLI targets and the host tree to one completed assembly."""
import json
import shutil
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if __name__ == "__main__":
    sys.path[:0] = [str(ROOT / "os/update"), str(ROOT / "scripts")]

import artifact
import runner_archive
import integrity


def contents(base: Path, commit: str) -> dict:
    trees = {name: integrity.fingerprint(base / name) for name in targets(base)}
    return {"commit": commit, "trees": trees}


def targets(base: Path) -> list[str]:
    arm = base / "release-arm64"
    return ["release", "release-arm64"] if arm.exists() or arm.is_symlink() else ["release"]


def record(build: Path, commit: str, arm: bool) -> None:
    receipt = contents(build, commit)
    if ("release-arm64" in receipt["trees"]) != arm:
        raise ValueError("unexpected set of assembled targets")
    with (build / "release.inputs").open("x", encoding="utf-8") as file:
        json.dump(receipt, file, sort_keys=True)


@contextmanager
def verified(build: Path, commit: str):
    """Sign a private copy. Never reopen mutable staging paths after checking."""
    receipt = json.loads(artifact.read_metadata(build / "release.inputs", 1024),
                         object_pairs_hook=artifact.unique_fields)
    if receipt != contents(build, commit):
        raise ValueError("assemble the current checkout again before signing")
    with tempfile.TemporaryDirectory(dir=build) as temp:
        snapshot = Path(temp)
        for name in receipt["trees"]:
            shutil.copytree(build / name, snapshot / name, symlinks=True)
        if receipt != contents(snapshot, commit):
            raise ValueError("build changed while copying")
        host = snapshot / "release"
        binaries = {"x86_64": host / "bin/aos"}
        if "release-arm64" in receipt["trees"]:
            binaries["aarch64"] = snapshot / "release-arm64/bin/aos"
        for arch, source in binaries.items():
            runner_archive.check_elf(artifact.read_metadata(source, runner_archive.LIMIT), arch)
        yield host, binaries


if __name__ == "__main__":
    record(ROOT / ".build", sys.argv[1], sys.argv[2:] == ["--arm64-cli"])
