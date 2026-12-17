#!/usr/bin/env python3
"""Check the Agent OS byte ABI from another process, including page boundaries."""

import ctypes as c
import sys
from pathlib import Path


def check(directory):
    library = c.CDLL(str(directory.resolve() / "libaos_bytes.so.1"))
    reductions(library)
    combined(library)
    classify(library)
    classify_batch(library)
    mixed_batch(library)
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


def combined(library):
    scan = library.aos_reduce_many_v1
    scan.argtypes = [c.c_void_p, c.c_size_t, c.POINTER(c.c_uint32), c.c_size_t, c.POINTER(c.c_uint64)]
    scan.restype = c.c_uint32
    # The bytes before and after the output must remain untouched. Errors
    # anywhere in the request must leave all result slots untouched as well.
    values = (c.c_uint64 * 34)(*([123456789] * 34))
    out = c.cast(c.byref(values, 8), c.POINTER(c.c_uint64))
    query = (c.c_uint32 * 64)(*([0, 0] * 32))
    for count in (0, 33, 1 << 32):
        assert scan(b"A", 1, query, count, out) == 0
    assert scan(b"A", 1, None, 1, out) == 0
    unaligned = c.cast(c.byref(query, 1), c.POINTER(c.c_uint32))
    assert scan(b"A", 1, unaligned, 1, out) == 0
    misaligned = c.cast(c.byref(values, 1), c.POINTER(c.c_uint64))
    assert scan(b"A", 1, query, 1, misaligned) == 0
    assert scan(b"A", 1, query, 1, None) == 0
    assert scan(b"A", 1 << 32, query, 1, out) == 0
    assert scan(None, 1, query, 1, out) == 0
    query[62] = 4
    query[63] = 256
    assert scan(b"A", 1, query, 32, out) == 0
    assert values[:] == [123456789] * 34
    query[63] = 0
    assert scan(b"A", 1, query, 32, out) == 32
    assert values[:] == [123456789] + [65] * 31 + [0, 123456789]
    ops = [(i, 0) for i in range(7)] + [(4, 255), (16, 10 * 257), (17, 127),
                                       (18, 245 * 256 + 255), (19, 255), (0, 0)]
    raw = (c.c_uint32 * (2 * len(ops)))(*(v for pair in ops for v in pair))
    for data in [b"", b"\x7f", b"\xff" * 511, b"\x00" * 32769, bytes(range(256)) * 550,
                 b"\xff" * (17 << 20)]:
        expected = [library.aos_reduce_bytes_v1(data, len(data), *op) for op in ops]
        values[1 + len(ops)] = 77
        assert scan(data or None, len(data), raw, len(ops), out) == len(ops)
        assert values[:len(ops) + 2] == [123456789, *expected, 77]


def classify_batch(library):
    scan = library.aos_classify_many_v1
    scan.argtypes = [c.c_char_p, c.c_size_t, c.c_char_p, c.c_size_t, c.c_void_p]
    scan.restype = c.c_uint32
    one = library.aos_classify_bytes_v1
    values = (c.c_uint64 * 34)(*[73] * 34)
    out = c.byref(values, 8)
    mask = sum(1 << x for x in (0, 9, 127, 128, 233, 255)).to_bytes(32, "little")
    other = bytes(x ^ 255 for x in mask)
    checks = [(code, table) for code in (4, 16, 17, 18, 19) for table in (mask, other, bytes(32))]
    checks = checks * 2 + [(4, mask), (4, mask)]
    raw = b"".join(bytes([code]) + bits for code, bits in checks)
    for count in (0, 33):
        assert scan(None, 0, raw, count, out) == 0
    assert scan(None, 1, raw, 1, out) == 0
    assert scan(None, 0, None, 1, out) == 0
    assert scan(None, 0, raw, 1, None) == 0
    assert scan(None, 0, raw, 1, c.byref(values, 1)) == 0
    for data in (b"A", b"A" * 32769):
        assert scan(data, len(data), raw[:-33] + bytes(33), 32, out) == 0
        assert values[:] == [73] * 34
    for data in (b"", b"\xff", b"ZZ" * 32769, bytes(range(256)) * 521):
        answers = [one(data, len(data), code, bits) for code, bits in checks]
        for n in (1, 2, 8, 9, 32):
            values[1 + n] = 77
            assert scan(data or None, len(data), raw, n, out) == n
            assert values[:n+2] == [73, *answers[:n], 77]

    # Large lists of unrelated masks can share one frequency table.
    sets = [bytes((b * (17 + 2 * i) ^ i) & 255 for b in range(32)) for i in range(32)]
    raw = b"".join(b"\x04" + bits for bits in sets)
    for data in (b"\x9b" * 262147, bytes(range(256)) * 65 + b"\0\xff"):
        assert scan(data, len(data), raw, 32, out) == 32
        counts = [data.count(b) for b in range(256)]
        answers = [sum(n for b,n in enumerate(counts) if bits[b >> 3] & (1 << (b & 7))) for bits in sets]
        assert values[:] == [73, *answers, 77]


def mixed_batch(library):
    run = library.aos_check_many_v1
    run.argtypes = [c.c_void_p, c.c_size_t, c.c_void_p, c.c_size_t, c.c_void_p]
    run.restype = c.c_uint32
    mask = ((1 << 255) | 1).to_bytes(32, "little")
    queries = [bytes(33), b"\x84" + mask, b"\x12\x17\x17" + bytes(30), b"\x91" + mask]
    packed = b"".join(queries * 8)
    block = bytes(range(256)) * 258
    output = (c.c_uint64 * 32)()
    for n in [0, 1, 23, 24, 255, 256, 4095, 4096, 65537]:
        data = block[:n]
        store = c.create_string_buffer(b"." + packed)
        assert run(data or None, n, c.addressof(store) + 1, 32, output) == 32
        assert list(output) == [sum(data), data.count(0) + data.count(255),
                                data.rfind(b"\x17") + 1, 2 if n > 1 else 0] * 8

    # A bad final record must leave every earlier slot untouched.
    before = bytes(output)
    for invalid in [b"\x07" + bytes(32), b"\x80" + mask, b"\x04\x00\x01" + bytes(30),
                    b"\x10\x01\x02" + bytes(30), bytes(32) + b"\x01"]:
        assert run(block, 17, packed[:-33] + invalid, 32, output) == 0
        assert bytes(output) == before
    for args in [(None, 1, packed, 32, output), (block, 1 << 32, packed, 32, output),
                 (block, 17, None, 1, output), (block, 17, packed, 0, output),
                 (block, 17, packed, 33, output), (block, 17, packed, 1, None),
                 (block, 17, packed, 1, c.addressof(output) + 1)]:
        assert run(*args) == 0
        assert bytes(output) == before


def classify(library):
    scan = library.aos_classify_bytes_v1
    scan.argtypes = [c.c_char_p, c.c_size_t, c.c_uint32, c.c_char_p]
    scan.restype = c.c_uint64
    bad = c.c_uint64(-1).value
    mask = sum(1 << x for x in (0, 9, 127, 128, 233, 255)).to_bytes(32, "little")
    assert scan(None, 0, 4, mask) == 0
    assert scan(None, 1, 4, mask) == bad
    assert scan(b"a", 1, 4, None) == bad
    assert scan(b"a", 1, 5, mask) == bad
    assert scan(b"a", 1 << 32, 4, mask) == bad
    data = bytes(range(256)) * 257
    assert [scan(data, len(data), code, mask) for code in (4, 16, 17, 18, 19)] == [
        6 * 257, 1, 2, len(data), len(data) - 1
    ]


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

    batch = api.batch("sum,count=0,first-in=10,last-in=10,first-out=0..254,min,max,and,or,xor,sum")
    assert batch(data) == (sum(data), 29, 11, 28 * 255 + 11, 0, 0, 254, 0, 255, 255, sum(data))
    assert batch(b"") == (0, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0)
    assert api.batch(",".join(["sum"] * 32))(b"abc") == (294,) * 32
    # Compare identical mixed expressions with and without the native library.
    original = api._load
    for loader in (original, lambda: None):
        api._load = loader
        query = api.batch("first-in=0+9..12,count-out=0+9..12,sum,count-in=9..13+11+0,last-out=128..255+1")
        assert query(bytes([9, 11, 0, 3, 255])) == (1, 2, 278, 3, 4)
        assert query(b"") == (0, 0, 0, 0, 0)
        assert query(data) == (1, len(data) - 5 * 29, sum(data), 6 * 29, len(data) - 127)
        single = [api.batch(op) for op in (
            "first-in=0+255", "last-in=0+255", "count-out=1..127+128..254",
            "first-out=65+66", "last-out=65+66",
        )]
        # Include misses and hits on both sides of the short edge and block cuts.
        for n in (0, 1, 63, 64, 65, 383, 384, 385, 32769):
            gap = b"A" * n
            for pad in (0, 62, 63, 64):
                data_in = b"B" * pad + b"\xff" + gap + b"\x00" + b"A" * pad
                for run, answer in zip(single, (pad + 1, len(data_in) - pad, 2,
                                                pad + 1, len(data_in) - pad)):
                    assert run(data_in) == (answer,)
                    assert run(gap) == (0,)
        # Multiple blocks with the only matches at unaligned boundaries.
        at_edge = api.batch("first-in=0+255,last-in=0+255,count-out=1..127+128..254")
        for size in (63, 64, 65, 32767, 32768, 32769, 65535, 65536, 65537):
            gap = b"A" * size
            assert at_edge(gap + b"\0\xff" + gap) == (size + 1, size + 2, 2)
            assert at_edge(gap) == (0, 0, 0)
    api._load = original
    for func, arg in [
        (api.batch, "count-in=1++2"), (api.batch, "count-out=3..2"),
        (api.batch, "last-out=0+"), (api.batch, "first-in=2+256"), (api.batch, "count=1+3"),
        (batch, bytearray(data)), (batch, None), (api.batch, "min,"),
        (api.batch, ",".join(["sum"] * 33)), (api.batch, "sum,unknown"),
        (api.batch, "count=1..3"), (api.batch, "last-out=2..0"), (api.batch, "count=256")
    ]:
        try:
            func(arg)
        except (ValueError, TypeError):
            continue
        raise AssertionError("invalid batch accepted")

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
    for name in ("NODE_OPTIONS", "NODE_V8_COVERAGE", "NYC_CONFIG", "NODE_INSPECT_RESUME_ON_START"):
        env.pop(name, None)
    with tempfile.TemporaryDirectory(dir=home) as work:
        root = Path(work)
        manifest = root / ".aos/ci.json"
        manifest.parent.mkdir()
        (root / "package.json").write_text("{}")
        fixtures = ("ops.test.cjs", "flags.test.cjs")
        shutil.copyfile(source, root / fixtures[0])
        shutil.copyfile(source.with_name("flag_cases.cjs"), root / fixtures[1])
        script = root / "loader-coverage.mts"
        script.write_text(
            'import {createRequire} from "node:module"\n'
            'import {strict as assert} from "node:assert"\n'
            'const stats = createRequire(import.meta.url)(process.env.AOS_BYTES_SDK+"/preload.cjs").stats\n'
            'const data: Uint8Array = new Uint8Array(65537).fill(5)\n'
            'const before = stats().calls\n'
            'const sum = data.reduce((total: number, x: number): number=>total+x, 0)\n'
            'assert.equal(sum, 327685)\n'
            'const {batch} = createRequire(import.meta.url)(process.env.AOS_BYTES_SDK+"/aos_bytes.cjs")\n'
            'const answer: Float64Array = batch("sum,first-in=5,last-in=5")(data)\n'
            'assert.deepEqual([...answer], [327685, 1, data.length])\n'
            'assert.equal(data.every((b: number): boolean => b >= 5 && b <= 9), true)\n'
            'assert.equal(data.findLastIndex((b: number) => b === 4), -1)\n'
            'assert.equal(data.some((x: number) => x === 9 || x === 32 || x >= 128), false)\n'
            'assert.equal(data.reduce((n: number, x: number) => n + (x === 3 || x === 5 ? 1 : 0), 0), data.length)\n'
            'assert.deepEqual([...batch("count-in=3+5,last-out=9..10+15")(data)], [data.length, data.length])\n'
            'assert.equal(data.every((b: number) => (b & 0x07) === 0b0101), true)\n'
            'assert.equal(data.reduce((n: number, x: number) => n + ((x ^ 4) <= 1 ? 1 : 0), 0), data.length)\n'
            'assert.equal(stats().calls - before, 7)\n'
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
        # Reuse the same TS body in the foreground. An eligible preview
        # records intent, while the script checks actual invocation counts.
        def foreground(*args, expected=0, **extra):
            process = subprocess.run(
                [binary, "ci", "exec", "--native-bytes", *args],
                cwd=root, env={**env, **extra}, capture_output=True, timeout=12,
            )
            assert process.returncode == expected, process.stderr[-512:]
            return process.stdout

        def preview(*args, **extra):
            page = json.loads(foreground("--plan", "--", *args, **extra))
            assert page["native_bytes"]["sdk"] is True
            return page["native_bytes"]["node_preloads"]

        assert preview("node", script) == preview("nodejs", script) == 1
        for argv in [("npm", "test"), ("sh", "-c", "node run"), ("node", b"raw-\xff"),
                     ("node", "--require=local"), ("node", "--experimental-test-coverage"),
                     ("node", "--experimental_test_coverage"), ("node", "--cpu_prof"),
                     ("node", "--env_file=.env"), ("node", "--inspect")]:
            assert preview(*argv) == 0, argv
        assert preview("node", script, NODE_OPTIONS="--trace-warnings") == 0
        assert preview("node", script, NODE_V8_COVERAGE="cov") == 0
        foreground("--", "node", script)
        foreground("--", "sh", "-ec", 'test -r "$AOS_BYTES_SDK/aos_json.h"')

        # Keep the preceding single calculation correct. Only the batch fails.
        script.write_text(script.read_text().replace("[327685,", "[327684,"))
        assert not run()
        foreground("--", "node", script, expected=1)
        preload = sdk / "preload.cjs"
        for fixture in fixtures:
            subprocess.run(["node", "--no-addons", "--require", preload, root / fixture],
                           env=dict(env, AOS_BYTES_SDK=str(sdk)), cwd=root,
                           check=True, timeout=10, stdout=subprocess.PIPE)
        guard = 'const api=require(process.argv[1]);if(api.stats().enabled)process.exit(1)'
        subprocess.run(["node", "--require", preload, "-e", guard, preload],
                       env=dict(env, NODE_V8_COVERAGE=str(root / "coverage")), cwd=root,
                       check=True, timeout=10)
        subprocess.run(["node", "--experimental_test_coverage", "--require", preload, "-e", guard, preload],
                       env=env, cwd=root, check=True, timeout=10, stdout=subprocess.PIPE)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions")
    check(Path(sys.argv[1]))
    print("Agent OS byte comparison ABI passed")
