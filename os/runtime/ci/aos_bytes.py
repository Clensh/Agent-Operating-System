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
    if hasattr(lib, "aos_classify_bytes_v1"):
        classify = lib.aos_classify_bytes_v1
        classify.argtypes = [c.c_char_p, c.c_size_t, c.c_uint32, c.c_char_p]
        classify.restype = c.c_uint64
    for symbol in ("aos_classify_many_v1", "aos_check_many_v1"):
        packed = getattr(lib, symbol, None)
        if packed is not None:
            packed.argtypes = [c.c_char_p, c.c_size_t, c.c_char_p, c.c_size_t, c.POINTER(c.c_uint64)]
            packed.restype = c.c_uint32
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


def _interval(term):
    a, sep, b = term.partition("..")
    lo, hi = _byte(a), _byte(b if sep else a)
    if lo > hi:
        raise ValueError("byte range is reversed")
    return lo, hi


def _decode(name):
    if name in _SIMPLE:
        return _SIMPLE[name], 0
    kind, _, value = name.partition("=")
    if kind == "count":
        return 4, _byte(value)
    if kind in _RANGE and "+" not in value:
        lo, hi = _interval(value)
        return _RANGE[kind], (lo << 8) | hi
    if kind not in _RANGE and kind not in ("count-in", "count-out"):
        raise ValueError("unknown byte operation")
    bits = 0
    for term in value.split("+"):
        lo, hi = _interval(term)
        bits |= (1 << (hi + 1)) - (1 << lo)
    if kind == "count-out":
        bits ^= (1 << 256) - 1
    return _RANGE.get(kind, 4), bits.to_bytes(32, "little")


def _members(data, code, mask, native):
    if native is not None:
        result = native(data, len(data), code, mask)
        if result == 0xFFFFFFFFFFFFFFFF:
            raise RuntimeError("native byte set rejected")
        return result

    # Without the optional library, translate one bounded block at a time
    # to membership flags in C. Searches check a short edge first.
    if code == 4:
        return builtins.sum(data[i:i + 32768].translate(mask).count(1)
                            for i in range(0, len(data), 32768))
    find = bytes.rfind if code & 2 else bytes.find
    offset = 0
    while offset < len(data):
        width = builtins.min(64 if offset == 0 else 32768, len(data) - offset)
        start = len(data) - offset - width if code & 2 else offset
        at = find(data[start:start + width].translate(mask), 1 - (code & 1))
        if at >= 0:
            return start + at + 1
        offset += width
    return 0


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


def _batch_call(lib, ops, method):
    call = getattr(lib, method, None)
    if not ops or call is None:
        return None
    import ctypes as c
    from struct import Struct

    n = len(ops)
    if method == "aos_check_many_v1":
        codes = b"".join(bytes([code]) + arg.to_bytes(32, "little") if type(arg) is int
                         else bytes([code | 128]) + arg for code, arg in ops)
    elif method == "aos_classify_many_v1":
        codes = b"".join(bytes([code]) + mask for code, mask in ops)
    else:
        codes = (c.c_uint32 * (2 * n))(*(x for pair in ops for x in pair))
    output = c.c_uint64 * n

    # Read all native-endian u64 results together. Each call owns its output.
    unpack = Struct(f"={n}Q").unpack

    def execute(data):
        result = output()
        if call(data, len(data), codes, n, result) != n:
            raise RuntimeError("native batch rejected")
        return unpack(result)

    return execute


_BOOL = bytes.maketrans(b"01", b"\x00\x01")


def _table(bits):
    # A bitmap is little-endian. Reverse the printed bits to put byte 0 first.
    binary = format(int.from_bytes(bits, "little"), "0256b")
    return binary[::-1].encode("ascii").translate(_BOOL)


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
    lib = _load()
    classify = getattr(lib, "aos_classify_bytes_v1", None)
    simple = tuple(type(arg) is int for _, arg in ops)
    plain = tuple(op for op, flag in zip(ops, simple) if flag)
    masks = tuple(op for op, flag in zip(ops, simple) if not flag)
    mixed = _batch_call(lib, ops, "aos_check_many_v1") if plain and masks else None
    ordinary = None if mixed else _batch_call(lib, plain, "aos_reduce_many_v1")
    grouped = _batch_call(lib, masks, "aos_classify_many_v1") if not mixed and len(masks) > 1 else None
    if not mixed and classify is None and grouped is None:
        masks = tuple((code, _table(mask)) for code, mask in masks)

    single = len(masks) == 1 and not plain
    if single:
        code, mask = masks[0]
        table = _table(mask) if classify is not None else mask
        find = bytes.rfind if code & 2 else bytes.find
        wanted = 1 - (code & 1)

    def check(data):
        if type(data) is not bytes:
            raise TypeError("expected immutable bytes")
        if len(data) > 0xFFFFFFFF:
            raise ValueError("too many input bytes")
        if mixed:
            return mixed(data)
        if single:
            # Avoid the FFI call on a small input or an immediate search hit.
            if len(data) <= 384:
                flags = data.translate(table)
                return (flags.count(1) if code == 4 else find(flags, wanted) + 1,)
            if code >= 16 and classify is not None:
                start = len(data) - 64 if code & 2 else 0
                hit = find(data[start:start + 64].translate(table), wanted)
                if hit >= 0:
                    return (start + hit + 1,)
            return (_members(data, code, mask, classify),)
        if not plain and grouped:
            return grouped(data)
        values = ordinary(data) if ordinary else (_ordinary(data, *op) for op in plain)
        if not masks:
            return tuple(values)
        selected = grouped(data) if grouped else (
            _members(data, code, arg, classify) for code, arg in masks)
        if not plain:
            return tuple(selected)
        a, b = iter(values), iter(selected)
        return tuple(next(a) if flag else next(b) for flag in simple)

    return check
