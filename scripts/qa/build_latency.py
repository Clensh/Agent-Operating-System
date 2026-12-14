"""Measure both sides of preparation. Every build or hit must run real code."""

import hashlib
import json
import subprocess
from collections import defaultdict

from qa.ceiling import rotation, sample, summarize

ROUNDS = 32


def source():
    def function(i):
        return (
            f"unsigned f{i}(unsigned v) {{return v * 1664525u + 1013904223u + {i}u;}}"
        )

    return "\n".join(
        [
            '#include "input.h"',
            "#include <stdio.h>",
            *(function(i) for i in range(ROUNDS)),
            "int main(void) {volatile unsigned v = INPUT;",
            *(f"v = f{i}(v);" for i in range(ROUNDS)),
            'printf("%u\\n", v); return 0;}',
            "",
        ]
    )


def answer(seed):
    for i in range(ROUNDS):
        seed = (seed * 1664525 + 1013904223 + i) % (1 << 32)
    return str(seed)


def benchmark(root, binary, count):
    def command(*args, data=b""):
        return subprocess.check_output(args, cwd=root, input=data, timeout=60)

    def cli(*args, **kwargs):
        return json.loads(command(binary, *args, **kwargs))

    def header(value):
        return f"#define INPUT {value}u\n"

    compiler = ["cc", "-O2", "main.c", "-o", "artifact"]
    steps = [
        {
            "id": "compile",
            "argv": compiler,
            "prepare": {"sources": ["main.c", "input.h"], "toolchain": "bench-v1"},
        },
        {"id": "run", "after": ["compile"], "argv": ["@artifact:compile"]},
    ]
    (root / ".aos").mkdir()
    (root / ".aos/ci.json").write_text(json.dumps({"version": 1, "steps": steps}))
    (root / "main.c").write_text(source())
    param = root / "input.h"
    param.write_text(header(0))
    (root / "Makefile").write_text(
        "artifact: main.c input.h\n\t" + " ".join(compiler) + "\n"
        ".PHONY: test\ntest: artifact\n\t./artifact\n"
    )
    command("git", "init", "-q")
    command("git", "add", ".")
    times = defaultdict(list)
    clones = 0

    def timed(name, fn):
        pair = sample(fn)
        if i >= 0:
            times[name].append(pair)

    def direct(force):
        flags = ["-B"] if force else []
        if command("make", "-s", *flags, "test").decode().strip() != expected:
            raise RuntimeError("incorrect Make output")

    def prime():
        result = cli("ci", "prime", "--patch", data=patch)
        if (
            not result["preparation_only"]
            or len(result["steps"]) != 1
            or result["steps"][0]["artifact"]["status"] != "built"
        ):
            raise RuntimeError("did not prepare a distinct new input")

    def pipeline(fresh):
        nonlocal clones
        result = cli("ci", "run", *(["--fresh"] if fresh else []))
        build, check = result["steps"]
        if (
            not result["ok"]
            or result["preparation_only"]
            or build["artifact"]["status"] != ("fresh" if fresh else "hit")
            or check["stdout"].strip() != expected
        ):
            raise RuntimeError("incorrect build, reuse or program output")
        if not fresh and i >= 0:
            clones += int(build["artifact"]["reflink"])

    cases = {
        "make_rebuild": lambda: direct(True),
        "aos_fresh": lambda: pipeline(True),
        "aos_prepared": lambda: pipeline(False),
    }
    for i in range(-1, count):
        before, after = header(i + 1), header(i + 2)
        expected = answer(i + 2)
        patch = json.dumps(
            {
                "edits": [
                    {
                        "path": "input.h",
                        "expected_sha256": hashlib.sha256(before.encode()).hexdigest(),
                        "changes": [{"old": before, "new": after}],
                    }
                ]
            }
        ).encode()
        timed("prepare_patch", prime)
        if param.read_text() != before:
            raise RuntimeError("preparation modified the source")
        cli("patch", "--apply", data=patch)
        if param.read_text() != after:
            raise RuntimeError("failed to publish the tested input")
        for name in rotation(cases, i):
            timed(name, cases[name])
        timed("make_unchanged", lambda: direct(False))
    return {"reflink_hits": clones, "results": summarize(times)}


def packing(root, binary, slots, count):
    """Eight CPU-bound translations and a very short independent header check."""
    from qa.ceiling import measure

    (root / ".aos").mkdir()
    (root / "main.c").write_text(source())
    header = "#define INPUT 7u\n"
    (root / "input.h").write_text(header)
    targets = " ".join(f"exe-{i}" for i in range(8))
    (root / "Makefile").write_text(
        f".PHONY: test {targets}\n"
        f"test: {targets}\n\t@for t in $^; do ./$$t || exit 1; done\n"
        f"{targets}:\n\t@$(CC) -O2 main.c -o $@\n"
    )
    header_check = ["cat", "input.h"]
    expected = (answer(7) + "\n") * 8
    manifest = root / ".aos/ci.json"
    threads = {}

    def direct():
        def command(*args):
            return subprocess.check_output(args, cwd=root, timeout=60, text=True)

        if (
            command("make", "-s", "-j", str(slots), "test") != expected
            or command(*header_check) != header
        ):
            raise RuntimeError("incorrect Make output")

    def graph(estimate):
        work = {"id": "compile", "runner": "make", "estimate_ms": 750}
        quick = {"id": "inspect", "argv": header_check}
        if estimate:
            quick["estimate_ms"] = 5
        manifest.write_text(json.dumps({"version": 1, "steps": [work, quick]}))
        page = json.loads(
            subprocess.check_output(
                [binary, "ci", "run", "--fresh"], cwd=root, timeout=90
            )
        )
        built, checked = page["steps"]
        threads.setdefault(
            "with_estimates" if estimate else "unestimated_check", []
        ).append(built["threads"])
        if not page["ok"] or built["stdout"] != expected or checked["stdout"] != header:
            raise RuntimeError("incorrect build graph result")

    results = measure(
        {
            "direct_make": direct,
            "unestimated_check": lambda: graph(False),
            "with_estimates": lambda: graph(True),
        },
        count,
    )
    return {
        "results": results,
        "build_threads": {name: items[1:] for name, items in threads.items()},
    }
