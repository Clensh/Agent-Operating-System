#!/usr/bin/env python3
"""Check the Agent OS byte ABI from another process, including page boundaries."""

import ctypes as c
import sys
from pathlib import Path


def check(directory):
    call = c.CDLL(str(directory.resolve() / "libaos_bytes.so.1")).aos_compare_bytes_v1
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


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions")
    check(Path(sys.argv[1]))
    print("Agent OS byte comparison ABI passed")
