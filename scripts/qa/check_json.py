"""Exercise the published ABI, including data ownership and concurrent lookups."""
import ctypes as c
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def check(directory):
    lib = c.CDLL(str(directory.resolve() / "libaos_json.so.1"))
    prepare = lib.aos_json_open_v1
    prepare.argtypes = [c.c_void_p, c.c_size_t, c.c_uint32, c.c_uint32]
    prepare.restype = c.c_uint64
    compare = lib.aos_json_check_v1
    compare.argtypes = [c.c_uint64, c.c_uint32, c.c_void_p, c.c_size_t]
    compare.restype = c.c_size_t
    release = lib.aos_json_close_v1
    release.argtypes = [c.c_uint64]
    release.restype = c.c_int
    invalid = c.c_size_t(-1).value
    for data, n, limit, count in [
        (None, 1, 1, 0), (b"[]", invalid, 1, 0), (b"[]", 2, 0, 0),
        (b"[]", 2, 17, 0), (b"[0]", 3, 1, 2), (b"{", 1, 1, 0),
    ]:
        assert not prepare(data, n, limit, count)

    first = b'{"a":1,"b":2}'
    original = c.create_string_buffer(first)
    single = prepare(original, len(first), 1, 0)
    original.value = b"null"
    sequence = b'[[1,2],{"x":9007199254740993}]'
    multi = prepare(sequence, len(sequence), 1, 2)
    assert single and multi and single != multi
    assert compare(single, 0, b'{"b":2,"a":1}', len(first)) == 0
    assert compare(single, 0, None, 1) == invalid
    assert compare(single, 0, first, invalid) == invalid
    assert compare(single, 1, first, len(first)) == invalid
    assert compare(multi, 0, sequence, len(sequence)) == invalid
    assert compare(multi, 3, b"0", 1) == invalid
    assert compare(multi, 1, b"[1,0]", 5) == 4
    assert compare(multi, 1, b"[1,2]", 5) == 0
    changed = b'{"x":9007199254740992}'
    assert compare(multi, 2, changed, len(changed)) == 6

    def lookup(i):
        if i % 2:
            return compare(multi, 1, b"[1,2]", 5)
        return compare(single, 0, first, len(first))

    with ThreadPoolExecutor(max_workers=4) as pool:
        tasks = [pool.submit(lookup, i) for i in range(64)]
        assert release(single) == 0
        for i, task in enumerate(tasks):
            assert task.result() in ((0,) if i % 2 else (0, invalid))
    assert release(single) == -1
    assert release(multi) == 0
    assert compare(single, 0, first, len(first)) == invalid


if __name__ == "__main__":
    import sys

    if not __debug__:
        raise RuntimeError("Enable assertions")
    check(Path(sys.argv[1]))
    print("Agent OS JSON comparison ABI passed")
