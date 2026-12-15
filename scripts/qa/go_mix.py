"""Reproduce the CPU and timer mix using real Go standard-library tests."""

import hashlib
import json
import re
import subprocess
from pathlib import Path

from .bench import LOG_COMMAND

PACKAGES = ["sort", "strconv", "text/template", "slices", "context", "io", "sync"]
TIMERS = [
    "AfterTick",
    "TickTimes",
    "AfterTimes",
    "AfterStop",
    "AfterQueuing",
    "Ticker",
    "Teardown",
    "MultiWakeupTicker",
    "Sleep",
    "MonotonicOverflow",
    "MonotonicAdd",
    "LocationRace",
    "After",
]


def compile_groups(root, env, workload):
    timers = workload != "go-split"
    packages = [] if workload == "go-timers" else PACKAGES
    env.update(
        GOMAXPROCS="1",
        CGO_ENABLED="0",
        GOENV="off",
        GOWORK="off",
        GOFLAGS="",
        GOTOOLCHAIN="local",
        GOPROXY="off",
        GOSUMDB="off",
        GOCACHE=str(root / "go-cache"),
    )
    sdk = subprocess.check_output(["go", "env", "GOROOT"], env=env, text=True).strip()
    binaries = root / "bin"
    binaries.mkdir()
    subprocess.run(
        [
            "go",
            "test",
            "-c",
            "-p=1",
            "-o",
            str(binaries) + "/",
            *packages,
            *(["time"] if timers else []),
        ],
        cwd=root,
        env=env,
        timeout=1200,
        check=True,
    )

    def case(name, package, pattern="."):
        binary = binaries / (Path(package).name + ".test")
        argv = [
            "sh",
            "-ec",
            LOG_COMMAND,
            "check",
            str(Path(sdk) / "src" / package),
            str(root / "logs" / name),
            str(binary),
            "-test.count=1",
            "-test.cpu=1",
            "-test.parallel=1",
            "-test.v",
            "-test.timeout=90s",
            "-test.run=" + pattern,
        ]
        return {"id": name, "argv": argv}

    (root / "logs").mkdir()
    cases = [case(Path(pkg).name, pkg) for pkg in packages]
    if timers:
        cases += [case(name, "time", "^Test" + name + "$") for name in TIMERS]
    if not packages:
        return {
            "id": "go",
            "threads": "auto",
            "memory_mib": 260,
            "suite": {"case_memory_mib": 40, "max_parallelism": 4, "cases": cases},
        }
    return {
        "id": "go",
        "memory_mib": 400,
        "suite": {"case_memory_mib": 128, "cases": cases},
    }


def verify(root, cases):
    outcomes = {}
    for case in cases:
        path = root / "logs" / case["id"]
        text = path.read_text()
        path.unlink()
        names = sorted(re.findall(r"^[ \t]*--- PASS: (\S+) ", text, re.MULTILINE))
        if (
            not names
            or (case["id"] in TIMERS and "Test" + case["id"] not in names)
            or not text.endswith("PASS\n")
            or re.search(r"--- (SKIP|FAIL):", text)
        ):
            raise RuntimeError(f"unverified {case['id']}\n{text[-800:]}")
        outcomes[case["id"]] = names
    return {
        "checks": sum(map(len, outcomes.values())),
        "names_sha256": hashlib.sha256(
            json.dumps(outcomes, sort_keys=True).encode()
        ).hexdigest(),
    }
