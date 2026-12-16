"""Check immutable serialized output with the native library in this release."""

from __future__ import annotations

import ctypes as c
import os
from pathlib import Path
import weakref

_library = c.CDLL(str(Path(__file__).resolve().with_name("libaos_json.so.1")))
_error = c.c_size_t(-1).value
_owner = os.getpid()


def _function(name, result, *args):
    fn = getattr(_library, f"aos_{name}_v1")
    fn.argtypes = args
    fn.restype = result
    return fn


def _bind(kind, *index):
    # Explicit lengths preserve embedded NULs. Only bytes may cross this
    # boundary. ctypes keeps the immutable input alive throughout the call.
    return (
        _function(kind + "_open", c.c_uint64, c.c_char_p, c.c_size_t, c.c_uint32, c.c_uint32),
        _function(kind + "_check", c.c_size_t, c.c_uint64, *index, c.c_char_p, c.c_size_t),
        _function(kind + "_close", c.c_int32, c.c_uint64),
    )


_json = _bind("json", c.c_uint32)
_records = _bind("records")


def _bytes(value):
    if type(value) is not bytes:
        raise TypeError("Expected bytes")


def _release(pid, close, handle):
    # A forked child must never touch a registry inherited from its parent.
    if os.getpid() == pid and close(handle):
        raise RuntimeError("Cannot close reference")


class _Reference:
    __slots__ = ("_pid", "_handle", "_check", "_count", "_release", "__weakref__")

    def __init__(self, api, data, max_mib, option):
        if os.getpid() != _owner:
            raise RuntimeError("Cannot use a native registry inherited across fork")
        _bytes(data)
        if type(max_mib) is not int or not 1 <= max_mib <= 16:
            raise ValueError("max_mib must be an integer from 1 through 16")
        prepare, self._check, close = api
        self._pid = _owner
        self._count = option if api is _json else 0
        self._handle = prepare(data, len(data), max_mib, option)
        if not self._handle:
            raise ValueError("Cannot compile reference within limits")
        try:
            self._release = weakref.finalize(self, _release, self._pid, close, self._handle)
        except BaseException:
            close(self._handle)
            raise

    def __reduce_ex__(self, protocol):
        raise TypeError("Native references cannot be copied or serialized")

    def first_difference(self, actual: bytes, index: int = 0) -> int | None:
        """Return None on equality or the one-based byte position of a difference."""
        if self._pid != os.getpid() or not self._release.alive:
            raise RuntimeError("Reference is closed or belongs to another process")
        _bytes(actual)
        if type(index) is not int or not int(self._count > 0) <= index <= self._count:
            raise ValueError("Invalid comparison index")
        if self._check is _json[1]:
            pos = self._check(self._handle, index, actual, len(actual))
        else:
            pos = self._check(self._handle, actual, len(actual))
        if pos == _error:
            raise ValueError("Reference unavailable, expired check or output over limit")
        return pos or None

    def assert_equal(self, actual: bytes, index: int = 0) -> None:
        pos = self.first_difference(actual, index)
        if pos is not None:
            raise AssertionError(f"Output differs at byte {pos}")

    def close(self):
        self._release()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def json(data: bytes, *, max_mib: int = 1, count: int = 0) -> _Reference:
    """A positive count selects an array of references indexed from 1 through count."""
    if type(count) is not int or not 0 <= count <= 2**32 - 1:
        raise ValueError("Invalid document count")
    return _Reference(_json, data, max_mib, count)


def records(data: bytes, *, max_mib: int = 1, delimiter: int = 10) -> _Reference:
    """Compare complete LF or NUL terminated records including duplicate counts."""
    if type(delimiter) is not int or delimiter not in (0, 10):
        raise ValueError("Expected a delimiter of 0 or 10")
    return _Reference(_records, data, max_mib, delimiter)
