"""Windows voice text adapter. The policy and number parser are in Rust.

The live session still supplies the reference Unicode normalization and
OpenCC converter. No callback or utterance is retained by the DLL.
"""
import ctypes as c
from functools import cache
import unicodedata

from .speech_detect import _native

NATIVE_WINDOWS = True
_LIMIT = 65536
_MAX_FIELDS = 512
_CONVERT = c.CFUNCTYPE(c.c_int32, c.c_void_p, c.c_size_t, c.c_void_p, c.c_size_t)


def _plain(value):
    if not isinstance(value, str) or len(value) > _LIMIT:
        raise ValueError("Invalid voice field")
    return unicodedata.normalize("NFKC", value).casefold()


@cache
def _converter():
    import opencc
    return opencc.OpenCC("t2s").convert


def _simplify(source, size, out, capacity):
    try:
        text = _converter()(c.string_at(source, size).decode("utf-8")).encode("utf-8")
        if not text or len(text) > capacity:
            return -1
        c.memmove(out, text, len(text))
        return len(text)
    except BaseException:
        # A ctypes callback must never leak an exception or return an
        # uninitialized length. Failed comparisons cannot allow an action.
        return -1


@cache
def _api():
    dll = _native()
    version = dll.vayun_voice_policy_abi
    version.argtypes, version.restype = (), c.c_uint32
    if version() != 1:
        raise OSError("Incompatible voice policy")
    query = dll.vayun_voice_query
    query.argtypes = (c.c_uint32, c.c_uint32, c.c_char_p, c.c_size_t, _CONVERT, c.c_void_p, c.c_size_t)
    query.restype = c.c_int32
    return query, _CONVERT(_simplify)


def _query(op, fields, flags=0, *, text=False):
    parts = []
    used = 0
    for part in fields:
        if not isinstance(part, str) or len(part) > _LIMIT or "\0" in part or len(parts) >= _MAX_FIELDS:
            raise ValueError("Invalid voice input")
        encoded = part.encode("utf-8")
        used += len(encoded) + bool(parts)
        if used > _LIMIT:
            raise ValueError("Voice input too large")
        parts.append(encoded)
    packed = b"\0".join(parts)
    capacity = min(_LIMIT * 16, 64 + used * 16) if text else 0
    out = c.create_string_buffer(capacity) if text else None
    query, simplify = _api()
    result = query(op, flags, packed, used, simplify, out, capacity)
    if result < 0 or (text and result > capacity):
        raise ValueError("Local voice comparison unavailable")
    return out[:result].decode("utf-8") if text else result


def _check(op, fields, *, failed=False):
    try:
        value = _query(op, (_plain(item) for item in fields))
        return bool(value) if value in (0, 1) else failed
    except (ValueError, OSError, AttributeError):
        return failed


def needs_checking(text):
    return _check(7, (text,), failed=True)


def read_back(text):
    return _query(8, (text, _plain(text)), text=True)


def heard_once(text):
    return _query(9, (text, _plain(text)), text=True)


def numbers_conflict(*texts):
    return _check(10, texts, failed=True)


def to_compare(text):
    return _query(11, (_plain(text),), text=True)


def quote_differs(quote, transcript):
    return _check(12, (quote, transcript), failed=True)


def is_yes(words):
    return _check(13, (words,))


def in_digits(text, more_to_come=False):
    return _query(14, (text,), int(bool(more_to_come)), text=True)


def ends_on_a_number(text):
    return bool(_query(15, (text,)))
