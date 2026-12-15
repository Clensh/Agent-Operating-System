"""Local imports for byte-heavy tests. Never replace process-wide builtins."""

import builtins
import functools
import operator

__all__ = ["available", "sum", "min", "max", "count", "reduce", "find_range"]


@functools.lru_cache(maxsize=1)
def _load():
    try:
        import ctypes as c
        from pathlib import Path

        library = Path(__file__).resolve().with_name("libaos_bytes.so.1")
        function = c.CDLL(str(library)).aos_reduce_bytes_v1
    except (ImportError, OSError, AttributeError):
        return None
    function.argtypes = [c.c_char_p, c.c_size_t, c.c_uint32, c.c_uint32]
    function.restype = c.c_uint64
    return function


def available():
    return _load() is not None


def _scan(data, op, arg=0):
    # ctypes may release the GIL. Only exact, immutable bytes can be borrowed.
    # An explicit length keeps embedded NULs and excludes the terminator.
    if type(data) is bytes and 1024 <= len(data) <= 0xFFFFFFFF:
        call = _load()
        if call is not None:
            value = call(data, len(data), op, arg)
            if value != 0xFFFFFFFFFFFFFFFF:
                return value
    return None


def sum(iterable, /, start=0):
    if type(start) is int and start == 0:
        value = _scan(iterable, 0)
        if value is not None:
            return value
    return builtins.sum(iterable, start)


def min(*args, **kwargs):
    if len(args) == 1 and not kwargs:
        value = _scan(args[0], 5)
        if value is not None:
            return value
    return builtins.min(*args, **kwargs)


def max(*args, **kwargs):
    if len(args) == 1 and not kwargs:
        value = _scan(args[0], 6)
        if value is not None:
            return value
    return builtins.max(*args, **kwargs)


def count(data, byte):
    if type(byte) is int and 0 <= byte <= 255:
        value = _scan(data, 4, byte)
        if value is not None:
            return value
    return data.count(byte)


def find_range(data, lo, hi, *, outside=False, reverse=False):
    """Zero-based position inside [lo, hi] or its complement, or -1 if absent."""
    if type(lo) is not int or type(hi) is not int:
        raise TypeError("expected integer byte bounds")
    if not 0 <= lo <= hi <= 255:
        raise ValueError("expected 0 <= lo <= hi <= 255")
    if type(outside) is not bool or type(reverse) is not bool:
        raise TypeError("outside and reverse must be booleans")
    if lo == hi and not outside and (type(data) is bytes or type(data) is bytearray):
        return data.rfind(lo) if reverse else data.find(lo)
    value = _scan(data, 16 + outside + 2 * reverse, (lo << 8) | hi)
    if value is not None:
        return value - 1
    indexes = range(len(data) - 1, -1, -1) if reverse else range(len(data))
    for i in indexes:
        if (lo <= data[i] <= hi) != outside:
            return i
    return -1


# Identity checks never invoke user-defined equality or hashing.
_OPERATORS = (operator.add, operator.xor, operator.or_, operator.and_)


def reduce(function, iterable, /, *args, **kwargs):
    if not args and not kwargs:
        for code, op in enumerate(_OPERATORS):
            if function is op:
                value = _scan(iterable, code)
                if value is not None:
                    return value
                break
    return functools.reduce(function, iterable, *args, **kwargs)
