"""Local imports for byte-heavy tests. Never replace process-wide builtins."""

import builtins
import functools
import operator

__all__ = ["available", "sum", "min", "max", "count", "reduce", "find_range", "batch"]


@functools.lru_cache(maxsize=1)
def _load():
    try:
        import ctypes as c
        from pathlib import Path

        library = Path(__file__).resolve().with_name("libaos_bytes.so.1")
        lib = c.CDLL(str(library))
        function = lib.aos_reduce_bytes_v1
    except (ImportError, OSError, AttributeError):
        return None
    function.argtypes = [c.c_char_p, c.c_size_t, c.c_uint32, c.c_uint32]
    function.restype = c.c_uint64
    if hasattr(lib, "aos_reduce_many_v1"):
        many = lib.aos_reduce_many_v1
        many.argtypes = [c.c_char_p, c.c_size_t, c.POINTER(c.c_uint32), c.c_size_t, c.POINTER(c.c_uint64)]
        many.restype = c.c_uint32
    return lib


def available():
    return _load() is not None


def _scan(data, op, arg=0):
    # ctypes may release the GIL. Only exact, immutable bytes can be borrowed.
    # An explicit length keeps embedded NULs and excludes the terminator.
    if type(data) is bytes and 1024 <= len(data) <= 0xFFFFFFFF:
        lib = _load()
        if lib is not None:
            value = lib.aos_reduce_bytes_v1(data, len(data), op, arg)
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


_SIMPLE = {"sum": 0, "xor": 1, "or": 2, "and": 3, "min": 5, "max": 6}
_RANGE = {"first-in": 16, "first-out": 17, "last-in": 18, "last-out": 19}


def _byte(text):
    if not text.isascii() or not text.isdigit() or len(text) > 3 or int(text) > 255:
        raise ValueError("expected a decimal byte from 0 to 255")
    return int(text)


def _decode(name):
    if name in _SIMPLE:
        return _SIMPLE[name], 0
    kind, _, value = name.partition("=")
    if kind == "count":
        return 4, _byte(value)
    if kind not in _RANGE:
        raise ValueError("unknown byte operation")
    a, sep, b = value.partition("..")
    lo, hi = _byte(a), _byte(b if sep else a)
    if lo > hi:
        raise ValueError("byte range is reversed")
    return _RANGE[kind], (lo << 8) | hi


def _ordinary(data, op, arg):
    if op == 0:
        return builtins.sum(data)
    if op == 4:
        return data.count(arg)
    if op == 5:
        return builtins.min(data, default=255)
    if op == 6:
        return builtins.max(data, default=0)
    if op >= 16:
        return find_range(data, arg >> 8, arg & 255,
                          outside=bool(op & 1), reverse=bool(op & 2)) + 1
    return functools.reduce(_OPERATORS[op], data, 255 if op == 3 else 0)


def batch(spec):
    """Compile 1–32 comma-separated checks for reuse on immutable bytes.

    Return a callable producing a fresh tuple. Positions start at 1 and
    a missing search returns 0, matching the C and stream interfaces.
    """
    if type(spec) is not str:
        raise TypeError("expected a string of byte operations")
    if len(spec) > 1024 or spec.count(",") >= 32:
        raise ValueError("at most 32 operations per buffer")
    ops = tuple(_decode(name) for name in spec.split(","))
    n = len(ops)
    call = getattr(_load(), "aos_reduce_many_v1", None)
    if call is not None:
        import ctypes as c

        codes = (c.c_uint32 * (2 * n))(*(x for pair in ops for x in pair))
        output = c.c_uint64 * n

    def check(data):
        if type(data) is not bytes:
            raise TypeError("expected immutable bytes")
        if len(data) > 0xFFFFFFFF:
            raise ValueError("too many input bytes")
        if call is None:
            return tuple(_ordinary(data, *op) for op in ops)
        values = output()
        if call(data, len(data), codes, n, values) != n:
            raise RuntimeError("native batch rejected")
        return tuple(values)

    return check
