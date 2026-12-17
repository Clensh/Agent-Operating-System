"""Prepare pinned software concurrently. Switch links only after all checks pass."""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "update")]
import sdk_bundle
import toolchain
from sdk_bundle import COMPANIONS, PROVIDERS, SUPPORT


def stage(name: str, spec: dict, tools: Path, cache: Path | None, offline: bool) -> Path:
    entry = sdk_bundle.validate(name, spec)
    target = tools / f"{name}-{spec['version']}"
    expected = spec["tree_sha256"]
    if target.exists() or target.is_symlink():
        if sdk_bundle.tree_digest(name, target) != expected:
            raise ValueError(f"{name} installed files differ from the signed release")
    else:
        if offline:
            raise ValueError(f"{name} missing from prepared tool set")
        with tempfile.TemporaryDirectory(dir=tools) as folder:
            fresh = sdk_bundle.extract(name, spec, Path(folder), cache)
            if fresh != expected:
                raise ValueError(f"{name} archive contents differ from the signed release")
            (Path(folder) / "stage").rename(target)
    if not (target / entry).is_file() or any(
        not (target / item).is_file() for item in COMPANIONS.get(name, {}).values()
    ):
        raise ValueError(f"{name} installation incomplete")
    return target / entry


def tools_for(manifest: Path) -> dict[str, dict]:
    # Older update managers compare providers.json byte for byte to decide
    # whether the user profile needs a migration checkpoint. Keep the hashes
    # of extracted files separate from the identity of the providers.
    specs = json.loads(manifest.read_bytes())
    support = json.loads((manifest.parent / "runtime/tools.json").read_bytes())
    if set(specs) != PROVIDERS or set(support) != SUPPORT:
        raise ValueError("unexpected tool set")
    specs.update(support)
    trees = json.loads((manifest.parent / "runtime/trees.json").read_bytes())
    if trees.keys() != specs.keys():
        raise ValueError("incomplete tool integrity manifest")
    for name, spec in specs.items():
        tree = trees[name]
        if (
            set(tree) != {"version", "tree_sha256", "staging_bytes"}
            or tree["version"] != spec["version"]
            or not re.fullmatch(r"[a-f0-9]{64}", tree["tree_sha256"])
            or type(tree["staging_bytes"]) is not int
            or tree["staging_bytes"] <= 0
        ):
            raise ValueError(f"{name} has inconsistent tool integrity metadata")
        spec.update(tree)
    return specs


def prepare(
    manifest: Path, root: Path, cache: Path | None = None, *, offline=False
) -> dict[str, Path]:
    specs = tools_for(manifest)
    tools = root / "opt/agent-os/tools"
    tools.mkdir(mode=0o755, parents=True, exist_ok=True)
    if root == Path("/") and not offline:
        # Leave room for the archive, expanded tree, and the system reserve.
        required = sum(
            spec["staging_bytes"]
            for name, spec in specs.items()
            if not (tools / f"{name}-{spec['version']}").exists()
        )
        if required and shutil.disk_usage(tools).free < required + 3 * 1024**3:
            raise OSError("insufficient free disk reserve for tool staging")
    # Bound simultaneous decompression and disk reads on two-core machines.
    # Start the largest tool trees first (LPT) so Swift does not strand one worker.
    ordered = sorted(
        specs.items(),
        key=lambda item: item[1].get("staging_bytes", 0),
        reverse=True,
    )
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        tasks = {n: pool.submit(stage, n, spec, tools, cache, offline) for n, spec in ordered}
        return {name: job.result() for name, job in tasks.items()}


def provision(manifest: Path, root: Path, cache: Path | None, *, offline=False) -> None:
    links = prepare(manifest, root, cache, offline=offline)
    sdk = root / "opt/agent-os/sdk"
    (sdk / "bin").mkdir(mode=0o755, parents=True, exist_ok=True)
    for name, commands in COMPANIONS.items():
        tools = root / "opt/agent-os/tools"
        parent = tools / links[name].relative_to(tools).parts[0]
        links.update({cmd: parent / path for cmd, path in commands.items()})
    assets = links.pop("novnc").parent.parent
    targets = {sdk / "novnc": assets}
    for name, binary in links.items():
        folder = root / "usr/local/bin" if name in PROVIDERS else sdk / "bin"
        targets[folder / name] = binary
    # Check for conflicts before changing any link. Replaying a previous
    # manifest must also work if power failed halfway through the switch.
    for link in targets:
        if link.is_symlink():
            path = link.readlink()
            if path.is_relative_to("/opt/agent-os/tools") and ".." not in path.parts:
                continue
            if (
                link.name in {"node", "npm", "npx"}
                and path == Path("/opt/agent-os/sdk/node-26.15.0/bin") / link.name
            ):
                continue
        if link.is_symlink() or link.exists():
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
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare-only", action="store_true")
    mode.add_argument("--activate-only", action="store_true")
    args = parser.parse_args()
    os.umask(0o022)
    slot = args.manifest.resolve().parent.parent
    native = (
        args.root == Path("/") and not args.cache and slot.parent == Path("/opt/agent-os/releases")
    )
    if args.prepare_only:
        prepare(args.manifest, args.root, args.cache)
        if native:
            toolchain.provision(slot, prepare=True)
    else:
        if native:
            toolchain.provision(slot, prepare=False)
        provision(
            args.manifest,
            args.root,
            args.cache,
            offline=args.activate_only or (args.root == Path("/") and not args.cache),
        )
