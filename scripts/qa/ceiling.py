"""Time equal CPU work sent directly and through the installed schedulers."""

import concurrent.futures
import hashlib
import json
import math
import resource
import statistics
import subprocess
import sys
import time
from pathlib import Path


def sample(run):
    def cpu():
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        return usage.ru_utime + usage.ru_stime

    before = cpu()
    start = time.perf_counter_ns()
    run()
    elapsed = time.perf_counter_ns() - start
    return elapsed, round((cpu() - before) * 1e9)


def rotation(cases, index):
    names = list(cases)
    start = index % len(names)
    return names[start:] + names[:start]


def measure(cases, count):
    values = {k: [] for k in cases}
    for i in range(-1, count):
        for name in rotation(cases, i):
            result = sample(cases[name])
            if i >= 0:
                values[name].append(result)
    return summarize(values)


def summarize(values):
    stats = {}
    for key, pairs in values.items():
        times = [wall for wall, _ in pairs]
        stats[key] = {
            "median_ms": round(statistics.median(times) / 1e6, 3),
            "p95_ms": round(sorted(times)[math.ceil(0.95 * len(times)) - 1] / 1e6, 3),
            "mean_cores": round(sum(cpu for _, cpu in pairs) / sum(times), 3),
            "samples_ns": times,
        }
    return stats


def cpu_work(root: Path, binary, slots, count, mib, previous=None, uneven=False):
    # No disk input or network. Use different inputs per shard and check all digests.
    script = """import hashlib,sys
chunk = bytes([int(sys.argv[1])]) * 1048576
h = hashlib.sha256()
for _ in range(int(sys.argv[2])): h.update(chunk)
print(h.hexdigest())
"""
    steps, expected = [], []
    # An uneven set has two small tasks per lane except one long task
    # declared last. The amount of hashing is identical to the even set.
    sizes = [mib] * (2 * slots)
    if uneven:
        sizes[-2:] = [2 * mib]
    for i, size in enumerate(sizes):
        argv = [sys.executable, "-IB", "-c", script, str(i), str(size)]
        steps.append({"id": str(i), "argv": argv})
        h = hashlib.sha256()
        block = bytes([i]) * (1 << 20)
        for _ in range(size):
            h.update(block)
        expected.append(h.hexdigest())
    plan = {"parallelism": slots, "steps": steps}
    stdin = json.dumps(plan).encode()
    (root / ".aos").mkdir()
    (root / ".aos/ci.json").write_text(json.dumps({"version": 1, **plan}))
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "add", ".aos/ci.json"], cwd=root, check=True)

    def invoke(step):
        return subprocess.check_output(
            step["argv"], cwd=root, timeout=30, text=True
        ).strip()

    def direct(pool):
        answers = list(map(invoke, steps) if pool is None else pool.map(invoke, steps))
        if answers != expected:
            raise RuntimeError("incorrect direct result")

    def scheduled(*args, data=b"", aos=binary):
        body = json.loads(
            subprocess.check_output([aos, *args], input=data, timeout=120, cwd=root)
        )
        if not body["ok"] or [s["stdout"].strip() for s in body["steps"]] != expected:
            raise RuntimeError("scheduler lost or changed work")

    with concurrent.futures.ThreadPoolExecutor(slots) as pool:
        if uneven:
            return measure(
                {
                    "default_order": lambda: scheduled("ci", "run", "--fresh"),
                    "learned_order": lambda: scheduled("ci", "run"),
                },
                count,
            )
        cases = {"direct_parallel": lambda: direct(pool)}
        if slots <= 8:
            cases["direct_serial"] = lambda: direct(None)
            cases["aos_run"] = lambda: scheduled("run", data=stdin)
        if previous:
            cases["previous_ci"] = lambda: scheduled("ci", "run", aos=previous)
        cases["aos_ci"] = lambda: scheduled("ci", "run")
        return measure(cases, count)
