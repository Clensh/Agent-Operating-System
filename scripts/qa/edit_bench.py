"""Time one-shot reads and guarded writes followed by a connected query."""

import contextlib
import hashlib
import json
import statistics
import subprocess
import time
from pathlib import Path

from .bench import request


def round_trip(root, path, binary, server):
    def cli(*args, data=None):
        output = subprocess.check_output([binary, *args], input=data, cwd=root, timeout=30)
        return json.loads(output)

    before = (root / path).read_bytes()
    old, new = ("1;", "2;") if b"1;" in before else ("2;", "1;")
    after = before.replace(old.encode(), new.encode())
    if before == after:
        raise ValueError("fixture change missing")
    digest = hashlib.sha256(after).hexdigest()

    # Reconcile the preceding trial before timing the next edit. Each binary
    # sees the same files and starts this step with a warm inventory.
    query = {"query": Path(path).name}
    request(server, "find_files", query)
    start = time.perf_counter_ns()
    content = cli("read", path)
    read = time.perf_counter_ns()
    edit = {
        "path": path,
        "expected_sha256": content["sha256"],
        "changes": [{"old": old, "new": new}],
    }
    out = cli("edit", "--apply", data=json.dumps(edit).encode())
    applied = time.perf_counter_ns()
    _, found = request(server, "find_files", query)
    end = time.perf_counter_ns()

    if not out["applied"] or out["after_sha256"] != digest or found["results"] != [path]:
        raise ValueError("guarded edit or lookup failed")
    _, check = request(server, "read_excerpt", {"path": path, "expected_sha256": digest})
    if check["lines"] != after.decode().splitlines():
        raise ValueError("stale contents after edit")
    return {
        "read": read - start,
        "edit": applied - read,
        "lookup": end - applied,
        "total": end - start,
    }


def benchmark_edits(root, trials, binary, baseline):
    path = "packages/lib000/src/module_000000.rs"
    binaries = {"candidate": binary}
    if baseline:
        binaries["baseline"] = baseline
    samples = {key: [] for key in binaries}
    with contextlib.ExitStack() as stack:
        servers = {
            key: stack.enter_context(
                subprocess.Popen(
                    [cmd, "mcp"], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE
                )
            )
            for key, cmd in binaries.items()
        }
        for i in range(-1, trials):
            for key in reversed(binaries) if i % 2 else binaries:
                timing = round_trip(root, path, binaries[key], servers[key])
                if i >= 0:
                    samples[key].append(timing)
        for server in servers.values():
            server.stdin.close()
            if server.wait(timeout=4):
                raise RuntimeError("MCP process failed")
    return {
        label: {
            "build": subprocess.check_output([binaries[label], "--version"], text=True).strip(),
            "median_ms": {
                key: round(statistics.median(row[key] for row in rows) / 1e6, 4) for key in rows[0]
            },
        }
        for label, rows in samples.items()
    }
