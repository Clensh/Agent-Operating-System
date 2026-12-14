"""Time complete, sequential file lookups, including process and index setup."""

import json
import statistics
import subprocess
import time

from .bench import request


def session(root, binary, names):
    with subprocess.Popen(
        [binary, "mcp"], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:

        def send(**message):
            server.stdin.write(json.dumps({"jsonrpc": "2.0", **message}).encode() + b"\n")
            server.stdin.flush()
            if "id" in message:
                return json.loads(server.stdout.readline())["result"]

        send(
            id=1,
            method="initialize",
            params={
                "protocolVersion": "2025-11-25",
                "clientInfo": {"name": "navigation", "version": "1"},
                "capabilities": {},
            },
        )
        send(method="notifications/initialized")
        tools = send(id=2, method="tools/list")["tools"]
        if not any(t["name"] == "find_files" for t in tools):
            raise ValueError("filename search unavailable")
        for name in names:
            yield request(server, "find_files", {"query": name})[1]["results"]

        server.stdin.close()
        if server.wait(timeout=4):
            raise RuntimeError("MCP process failed")


def navigation(root, binary, count, trials, command):
    # Each query names a different file. Do not construct the next path from a
    # previous answer. This test assumes an unchanged checkout between calls.
    indices = [i * (count - 1) // 19 for i in range(20)]
    names = [f"module_{i:06d}.rs" for i in indices]
    expected = [[f"packages/lib{i // 1000:03d}/src/{name}"] for i, name in zip(indices, names)]

    def fresh_git():
        for name in names:
            yield command("git", "ls-files", "--", "*/" + name).decode().splitlines()

    def cached_git():
        # A client can keep the list itself when it doesn't need change tracking.
        paths = {}
        for path in command("git", "ls-files", "-z").decode().split("\0")[:-1]:
            paths.setdefault(path.rsplit("/", 1)[-1], []).append(path)
        for name in names:
            yield paths[name]

    cases = {
        "git": fresh_git,
        "cached_git": cached_git,
        "mcp": lambda: session(root, binary, names),
    }
    series = {case: [[] for _ in names] for case in cases}
    order = list(cases)
    for trial in range(-1, trials):
        offset = trial % len(order)
        for case in order[offset:] + order[:offset]:
            start = time.perf_counter_ns()
            for i, (result, target) in enumerate(zip(cases[case](), expected, strict=True)):
                elapsed = (time.perf_counter_ns() - start) / 1e6
                if result != target:
                    raise ValueError(f"{case} returned {result!r} in place of {target!r}")
                if trial >= 0:
                    series[case][i].append(elapsed)
    return {
        case: [round(statistics.median(values), 4) for values in samples]
        for case, samples in series.items()
    }
