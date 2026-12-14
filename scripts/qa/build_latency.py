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
