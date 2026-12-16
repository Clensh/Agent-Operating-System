"""Small, native CI downloads. The host updater has its own release format."""
import hashlib
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

import artifact
import runner_archive as archive
from runner_archive import COMMAND, LIMIT, MACHINES

INDEX = "aos-cli.signed"


def name(arch: str) -> str:
    if arch not in MACHINES:
        raise ValueError("unsupported Linux command architecture")
    return f"aos-linux-{arch}.tar.gz"


def sign(document: Path, key: Path) -> bytes:
    subprocess.run(
        ["ssh-keygen", "-Y", "sign", "-q", "-f", str(key), "-n", "agent-os-v1", str(document)],
        check=True,
        timeout=120,
    )
    packet = document.read_bytes() + Path(f"{document}.sig").read_bytes()
    artifact.split_signed(packet)
    return packet


def publish(binaries: dict[str, Path], folder: Path, key: Path, release: dict) -> None:
    """Bind the exact reviewed release to independent compressed commands."""
    artifact.validate(release, int(time.time()))
    if "x86_64" not in binaries or not binaries.keys() <= MACHINES.keys():
        raise ValueError("invalid CLI targets")
    records = {}
    for arch, source in binaries.items():
        bundle = folder / name(arch)
        archive.write(source.parent.parent, bundle, archive.FILES)
        data = archive.runner(bundle, arch)[COMMAND]
        compressed = artifact.read_metadata(bundle, LIMIT)
        records[arch] = {
            "sha256": hashlib.sha256(compressed).hexdigest(),
            "size": len(compressed),
            "executable_sha256": hashlib.sha256(data).hexdigest(),
        }
    # The outer document has a different schema. It can never authorize
    # a host installation even though both documents use the release key.
    index = {"format": "aos-cli-v1", "release": release, "commands": records}
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        path = Path(temp) / "index.json"
        path.write_text(json.dumps(index, sort_keys=True, indent=2) + "\n", encoding="utf-8")
        packet = sign(path, key)
    with (folder / INDEX).open("xb") as out:
        out.write(packet)


def authenticate(packet: bytes, trust: Path, version: str, ref: str) -> dict:
    body, signature = artifact.split_signed(packet)
    with tempfile.NamedTemporaryFile() as sig:
        sig.write(signature)
        sig.flush()
        subprocess.run(
            ["ssh-keygen", "-Y", "verify", "-f", str(trust), "-I", "agent-os",
             "-n", "agent-os-v1", "-s", sig.name],
            input=body, capture_output=True, check=True, timeout=5,
        )
    doc = json.loads(body, object_pairs_hook=artifact.unique_fields)
    if (
        type(doc) is not dict
        or set(doc) != {"format", "release", "commands"}
        or doc["format"] != "aos-cli-v1"
    ):
        raise ValueError("unexpected CLI release document")
    meta = doc["release"]
    artifact.validate(meta, int(time.time()))
    if meta["version"] != version or (
        re.fullmatch(r"[a-fA-F0-9]{40}", ref) and meta["commit"] != ref.lower()
    ):
        raise ValueError("the signed release does not match the requested action")
    records = doc["commands"]
    if (
        type(records) is not dict
        or "x86_64" not in records
        or not records.keys() <= MACHINES.keys()
    ):
        raise ValueError("invalid CLI targets")
    for item in records.values():
        if (
            type(item) is not dict
            or set(item) != {"sha256", "size", "executable_sha256"}
            or type(item["size"]) is not int
            or not 1 <= item["size"] <= LIMIT
            or not all(isinstance(item[k], str) and re.fullmatch("[a-f0-9]{64}", item[k])
                       for k in ("sha256", "executable_sha256"))
        ):
            raise ValueError("malformed CLI download record")
    return records


def unpack(path: Path, info: dict, arch: str, dest: Path) -> None:
    """Decompress only verified bytes and bound the output independently."""
    frozen = artifact.verify_bundle(path, info, dest.parent / "verified.gz")
    files = archive.runner(frozen, arch)
    if hashlib.sha256(files[COMMAND]).hexdigest() != info["executable_sha256"]:
        raise ValueError("CLI digest mismatch")
    dest.mkdir(mode=0o700)
    # Construct every path locally, after verifying the complete set of bytes.
    for member in archive.FILES:
        path = dest / member
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as file:
            file.write(files[member])
    (dest / COMMAND).chmod(0o700)


def download(folder: Path, trust: Path, version: str, ref: str, arch: str) -> str:
    asset = name(arch)
    prefix = f"{artifact.RELEASES_URL}/download/v{version}"
    path = folder / INDEX
    artifact.fetch(f"{prefix}/{INDEX}", path, artifact.MAX_SIGNED)
    records = authenticate(artifact.read_metadata(path, artifact.MAX_SIGNED), trust, version, ref)
    if arch not in records:
        raise ValueError("this release has no CLI for this architecture")
    info = records[arch]
    source = folder / asset
    artifact.fetch(f"{prefix}/{asset}", source, info["size"])
    unpack(source, info, arch, folder / "runner")
    return str(folder / "runner" / COMMAND)
