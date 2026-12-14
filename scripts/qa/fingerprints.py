"""Measure Git fingerprinting with changing data at the 16 MiB observation limit."""

import hashlib
import json
import os
import subprocess
from functools import partial

from .ceiling import rotation, sample


def digest(paths):
    # Independent encoding of untracked, non-executable files in an unborn repo.
    h = hashlib.sha256(b"agent-os/git/v1\0# branch.oid (initial)")
    for file in paths:
        body = file.read_bytes()
        h.update(b"\0? " + file.name.encode() + b"\0\0")
        h.update(len(body).to_bytes(8, "little"))
        h.update(body)
    return h.hexdigest()


def compare(root, options):
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_OPTIONAL_LOCKS": "0",
    }
    subprocess.run(
        ["git", "init", "-q", "--template=", "-b", "main"],
        cwd=root,
        env=env,
        timeout=30,
        check=True,
    )
    paths = [root / f"file-{i:03}.txt" for i in range(32)]
    for file in paths:
        file.write_bytes(hashlib.shake_256(file.name.encode()).digest(512 * 1024))

    def verify(binary, expected):
        report = json.loads(
            subprocess.check_output(
                [binary, "fingerprint"], cwd=root, env=env, timeout=30
            )
        )
        if (
            report["changes"] != len(paths)
            or report["unverified"]
            or report["sha256"] != expected
        ):
            raise RuntimeError("incorrect Git fingerprint")

    versions = {"current": options.binary}
    if options.previous:
        versions["previous"] = options.previous
    samples = []
    for trial in range(-1, options.trials):
        with paths[trial % len(paths)].open("r+b") as output:
            output.seek(20302)
            output.write((trial + 1).to_bytes(4, "little"))
        expected = digest(paths)

        for version in rotation(versions, trial):
            wall, cpu = sample(partial(verify, versions[version], expected))
            samples.append(
                {
                    "version": version,
                    "trial": trial,
                    "wall_ms": round(wall / 1e6, 3),
                    "cpu_ms": round(cpu / 1e6, 3),
                    "sha256": expected,
                }
            )

    return {"workload": "inputs", "trials": options.trials, "samples": samples}
