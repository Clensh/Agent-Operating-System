#!/usr/bin/env python3
"""Check the Agent OS byte ABI from another process, including page boundaries."""

import ctypes as c
import sys
from pathlib import Path


def check(directory):
    library = c.CDLL(str(directory.resolve() / "libaos_bytes.so.1"))
    reductions(library)
    python_adapter(directory)
    call = library.aos_compare_bytes_v1
    call.argtypes = [c.c_void_p, c.c_size_t] * 2
    call.restype = c.c_size_t
    invalid = c.c_size_t(-1).value
    assert call(None, 0, None, 0) == 0
    assert call(None, 0, b"x", 1) == 1
    assert call(b"x", 1, None, 0) == 1
    assert call(None, 1, b"x", 1) == invalid
    assert call(b"x", 1, None, 1) == invalid
    assert call(b"x", invalid, b"x", 1) == invalid
    assert call(b"x", 1, b"x", invalid) == invalid
    data = bytes(range(256)) * 33
    other = c.create_string_buffer(b"." + data)
    addr = c.addressof(other) + 1
    n = len(data)
    assert call(data, n, addr, n) == 0
    assert call(addr, n, addr, n) == 0
    for i in [*range(513), 1023, 1024, 4095, 4096, 4097, n - 1]:
        assert call(data, i, addr, i) == 0
        assert call(data, n, addr, i) == i + 1
        assert call(addr, i, data, n) == i + 1
        other[i + 1] = data[i] ^ 128
        assert call(data, n, addr, n) == i + 1
        assert call(addr, n, data, i + 1) == i + 1
        other[i + 1] = data[i]


def reductions(library):
    import operator
    from functools import reduce

    call = library.aos_reduce_bytes_v1
    call.argtypes = [c.c_void_p, c.c_size_t, c.c_uint32, c.c_uint32]
    call.restype = c.c_uint64
    invalid = c.c_uint64(-1).value
    assert call(None, 0, 0, 0) == 0
    assert call(None, 1, 0, 0) == invalid
    assert call(b"x", 1 << 32, 1, 0) == invalid
    assert call(b"x", 1, 7, 0) == invalid
    assert call(b"x", 1, 0, 1) == invalid
    assert call(b"x", 1, 4, 256) == invalid
    for op in range(16, 20):
        assert call(None, 0, op, 0) == 0
        assert call(b"x", 1, op, 256) == invalid
        assert call(b"x", 1, op, 65536) == invalid
    storage = c.create_string_buffer(bytes(range(256)) * 258)
    start = c.addressof(storage) + 13
    for n in [*range(130), 255, 256, 511, 4095, 4096, 65535, 65536, 65537]:
        data = c.string_at(start, n)
        expected = [
            sum(data), reduce(operator.xor, data, 0), reduce(operator.or_, data, 0),
            reduce(operator.and_, data, 255), data.count(0),
            min(data, default=255), max(data, default=0),
        ]
        for op, value in enumerate(expected):
            assert call(start, n, op, 0) == value, (n, op)
        assert call(start, n, 4, 255) == data.count(255)
        for lo, hi in [(0, 0), (0, 255), (31, 127), (128, 255), (252, 252)]:
            for outside in (False, True):
                hits = [i + 1 for i, b in enumerate(data) if (lo <= b <= hi) != outside]
                arg = (lo << 8) | hi
                assert call(start, n, 16 + outside, arg) == (hits[0] if hits else 0)
                assert call(start, n, 18 + outside, arg) == (hits[-1] if hits else 0)
    # A 32-bit accumulator silently wraps here.
    size = 17 << 20
    assert call(b"\xff" * size, size, 0, 0) == 255 * size


def python_adapter(directory):
    import builtins
    import functools
    import importlib.util
    import operator

    src = directory / "aos_bytes.py"
    spec = importlib.util.spec_from_file_location("aos_bytes", src)
    api = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(api)
    data = bytes(range(255)) * 29
    assert api.available()
    assert api.sum(data) == sum(data)
    for value in (data, bytearray(data), data[:12], b""):
        assert api.find_range(value, 50, 90) == value.find(b"2")
        assert api.find_range(value, 50, 90, reverse=True) == value.rfind(b"Z")
        assert api.find_range(value, 0, 255, outside=True) == -1
        assert api.find_range(value, 0, 253, outside=True, reverse=True) == value.rfind(b"\xfe")
    assert api.min(data) == min(data) and api.max(data) == max(data)
    assert api.count(data, 0) == 29 and api.count(data, 255) == 0
    for op in (operator.add, operator.xor, operator.or_, operator.and_):
        assert api.reduce(op, data) == functools.reduce(op, data)
        assert api.reduce(op, data, 73) == functools.reduce(op, data, 73)
    assert api.min(data, key=lambda x: -x) == 254
    assert api.max([], default=-1) == -1
    assert api.min(2, 1) == 1
    assert api.sum(data, start=1.5) == sum(data, start=1.5)
    assert api.sum(bytearray(data)) == sum(data)
    assert api.count(data, b"\x00\x01") == 29
    assert api.sum is not builtins.sum and api.reduce is not functools.reduce

    class Custom(bytes):
        def __iter__(self):
            yield 101
            yield 103

    assert api.sum(Custom(data)) == 204
    assert api.max(Custom(data)) == 103
    seen = []
    assert api.reduce(lambda a, b: seen.append(b) or a + b, data, 0) == sum(data)
    assert bytes(seen) == data
    for func, args, err in [
        (api.reduce, (operator.xor, b""), TypeError),
        (api.find_range, (data, 2, 1), ValueError), (api.find_range, (data, 1, 256), ValueError),
        (api.max, (b"",), ValueError), (api.count, (data, 256), ValueError),
    ]:
        try:
            func(*args)
        except err:
            continue
        raise AssertionError("invalid input accepted")


def node_adapter(binary, sdk, home):
    """Run unchanged JS and typed TS through CI, with real failure controls."""
    import json
    import os
    import shutil
    import subprocess
    import tempfile

    source = Path(__file__).with_name("byte_cases.cjs")
    env = dict(os.environ, HOME=str(home), AOS_CONFIG=str(home / "config"),
               XDG_CACHE_HOME=str(home / "cache"))
    for name in ("NODE_OPTIONS", "NODE_V8_COVERAGE", "NYC_CONFIG"):
        env.pop(name, None)
    with tempfile.TemporaryDirectory(dir=home) as work:
        root = Path(work)
        manifest = root / ".aos/ci.json"
        manifest.parent.mkdir()
        (root / "package.json").write_text("{}")
        shutil.copyfile(source, root / "ops.test.cjs")
        script = root / "loader-coverage.mts"
        script.write_text(
            'import {createRequire} from "node:module"\n'
            'import {strict as assert} from "node:assert"\n'
            'const stats = createRequire(import.meta.url)(process.env.AOS_BYTES_SDK+"/preload.cjs").stats\n'
            'const data: Uint8Array = new Uint8Array(65537).fill(5)\n'
            'const before = stats().calls\n'
            'const sum = data.reduce((total: number, x: number): number=>total+x, 0)\n'
            'assert.equal(sum, 327685)\n'
            'assert.equal(data.every((b: number): boolean => b >= 5 && b <= 9), true)\n'
            'assert.equal(data.findLastIndex((b: number) => b === 4), -1)\n'
            'assert.equal(stats().calls - before, 3)\n'
        )
        manifest.write_text(json.dumps({"version": 1, "steps": [
            {"id": "builtin", "runner": "node", "native_bytes": True},
            {"id": "typed", "after": ["builtin"], "native_bytes": True,
             "suite": {"case_memory_mib": 72, "cases": [
                 {"id": "ts", "argv": ["node", "loader-coverage.mts"]},
                 {"id": "other", "argv": ["sh", "-ec", 'test -r "$AOS_BYTES_SDK/aos_bytes.h"']},
             ]}},
        ]}))

        def run():
            p = subprocess.run([binary, "ci", "run", "--fresh"], cwd=root,
                               env=env, capture_output=True, timeout=30)
            result = json.loads(p.stdout)
            assert result["steps"][0]["ok"], result["steps"][0]
            assert all(x["native_bytes"] == {"sdk": True, "node_preloads": 1}
                       for x in result["steps"]), result
            assert (p.returncode == 0) == result["ok"]
            if not result["ok"]:
                assert result["steps"][1]["suite"]["first_failure"] == "ts", result
            return result["ok"]

        assert run()
        script.write_text(script.read_text().replace("327685", "327684"))
        assert not run()
        preload = sdk / "preload.cjs"
        subprocess.run(["node", "--no-addons", "--require", preload, root / "ops.test.cjs"],
                       env=dict(env, AOS_BYTES_SDK=str(sdk)), cwd=root,
                       check=True, timeout=10, stdout=subprocess.PIPE)
        guard = 'const api=require(process.argv[1]);if(api.stats().enabled)process.exit(1)'
        subprocess.run(["node", "--require", preload, "-e", guard, preload],
                       env=dict(env, NODE_V8_COVERAGE=str(root / "coverage")), cwd=root,
                       check=True, timeout=10)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions")
    check(Path(sys.argv[1]))
    print("Agent OS byte comparison ABI passed")
