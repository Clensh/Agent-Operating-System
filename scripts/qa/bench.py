"""Create the same Git inventory for both benchmark suites."""

import argparse
import json
import shutil
import subprocess
import time
from pathlib import Path

# Record native reports without interpolating paths or arguments into shell code.
LOG_COMMAND = 'cd "$1" && log=$2 && shift 2 && exec "$@" >"$log" 2>&1'

SYMBOLS = ["last_declaration", "verify_change", "open_workspace", "rebuild_map"]


def executable(name):
    """Resolve relative binary paths before entering a temporary checkout."""
    command = shutil.which(name)
    if not command:
        raise argparse.ArgumentTypeError(f"cannot find executable {name}")
    return str(Path(command).resolve())


def fixture(root, count, materialize):
    def git(*args, data=b""):
        return subprocess.run(
            ["git", *args], input=data, capture_output=True, cwd=root, check=True
        ).stdout

    git("init", "-q", "-b", "main")
    body = b"pub fn example() { let level = 1; }\n"
    oid = git("hash-object", "-w", "--stdin", data=body).strip().decode()
    tail = body + b"".join(f"pub fn {name}() {{}}\n".encode() for name in SYMBOLS)
    last_oid = git("hash-object", "-w", "--stdin", data=tail).strip().decode()

    def entry(i):
        name = f"packages/lib{i // 1000:03d}/src/module_{i:06d}.rs"
        if materialize:
            file = root / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(tail if i == count - 1 else body)
        digest = last_oid if i == count - 1 else oid
        return f"100644 {digest}\t{name}\0".encode()

    git("update-index", "-z", "--index-info", data=b"".join(entry(i) for i in range(count)))


def request(process, name, args):
    req = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": args},
    }
    data = json.dumps(req).encode() + b"\n"
    begin = time.perf_counter_ns()
    process.stdin.write(data)
    process.stdin.flush()
    resp = json.loads(process.stdout.readline())["result"]
    elapsed = (time.perf_counter_ns() - begin) / 1e6
    if resp["isError"]:
        raise RuntimeError(resp["content"])
    return elapsed, json.loads(resp["content"][0]["text"])
