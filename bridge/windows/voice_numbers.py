"""Windows voice text adapter. The policy and number parser are in Rust.

Send the original fields in one call. Rust normalizes only spoken text
and keeps intent tags, answers and literal readback sources intact.
"""
import ctypes as c
from functools import cache

from .speech_detect import _native

NATIVE_WINDOWS = True
_LIMIT = 65536
_MAX_FIELDS = 512


@cache
def _api():
    dll = _native()
    version = dll.vayun_voice_policy_abi
    version.argtypes, version.restype = (), c.c_uint32
    if version() != 3:
        raise OSError("Incompatible voice policy")
    query = dll.vayun_voice_query_v3
    query.argtypes = (c.c_uint32, c.c_uint32, c.c_char_p, c.c_size_t, c.c_void_p, c.c_size_t)
    query.restype = c.c_int32
    return query


def _query(op, fields, flags=0, *, text=False):
    parts = []
    used = 0
    for part in fields:
        if not isinstance(part, str) or len(part) > _LIMIT or "\0" in part or len(parts) >= _MAX_FIELDS:
            raise ValueError("Invalid voice input")
        encoded = part.encode("utf-8")
        used += len(encoded) + bool(parts)
        # The Rust policy enforces the original 64-KiB post-normalization budget.
        if used > _LIMIT * 16:
            raise ValueError("Voice input too large")
        parts.append(encoded)
    packed = b"\0".join(parts)
    capacity = (64 if op == 6 else min(_LIMIT * 16, 64 + used * 16)) if text else 0
    out = c.create_string_buffer(capacity) if text else None
    result = _api()(op, flags, packed, used, out, capacity)
    if result < 0 or (text and result > capacity):
        raise ValueError("Local voice comparison unavailable")
    return out[:result].decode("utf-8") if text else result


def _check(op, fields, *, failed=False):
    try:
        value = _query(op, fields)
        return bool(value) if value in (0, 1) else failed
    except (ValueError, OSError, AttributeError):
        return failed


def needs_checking(text):
    return _check(7, (text,), failed=True)


def read_back(text):
    return _query(8, (text,), text=True)


def heard_once(text):
    return _query(9, (text,), text=True)


def numbers_conflict(*texts):
    return _check(10, texts, failed=True)


def to_compare(text):
    return _query(11, (text,), text=True)


def quote_differs(quote, transcript):
    return _check(12, (quote, transcript), failed=True)


def is_yes(words):
    return _check(13, (words,))


def in_digits(text, more_to_come=False):
    return _query(14, (text,), int(bool(more_to_come)), text=True)


def ends_on_a_number(text):
    return bool(_query(15, (text,)))
