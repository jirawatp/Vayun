"""Windows worker adapter for the area and target checks in native/vision.

The worker keeps the original images and text. The library borrows
per-call normalized data and returns only measurements and line indices.
"""
import ctypes as c
import struct
import sys
from dataclasses import dataclass
from functools import cache

from . import pixels
from .pixel_types import Box, Look, Seen, Unreadable, _kind, _norm, quoted, seen

__all__ = ["Seen", "Control", "ICON", "buttons_corner", "touches", "quoted", "seen",
           "_norm", "control", "differs", "Grid", "differing", "grid", "lines_in",
           "new_text", "outside", "over", "placed_lines_in", "wordy", "check_native"]

ICON = 40
_SIZE = c.c_int32 * 2
_HEADER = struct.Struct("<4iIIB")
_MAX_LINES = 8192


class _Buffer(c.Structure):
    _fields_ = [("data", c.c_char_p), ("length", c.c_size_t)]

    def __init__(self, data):
        super().__init__(data, len(data))


class _Map(c.Structure):
    _fields_ = [("data", _Buffer), ("width", c.c_uint32), ("height", c.c_uint32)]


class _Screen(c.Structure):
    _fields_ = [("size", _SIZE), ("content", _SIZE), ("scale", c.c_double), ("lines", _Buffer)]


class _Target(c.Structure):
    _fields_ = [("size", _SIZE), ("rect", pixels._Rect), ("text", _Buffer), ("lines", _Buffer)]


@cache
def _native():
    dll = pixels._native()
    rect, reply = c.POINTER(pixels._Rect), c.POINTER(pixels._Reply)
    index, length, number = c.c_uint32, c.c_size_t, c.c_double
    try:
        for func, args in (
            (dll.vayun_grid, (pixels._Image, index, index, c.c_void_p, length, reply)),
            (dll.vayun_patch, (index, _Map, _Map, rect, reply)),
            (dll.vayun_placed, (rect, length, rect, c.c_void_p)),
            (dll.vayun_new_text, (_Buffer, _Buffer, reply)),
            (dll.vayun_corner, (c.c_int32, c.c_int32, number, index, reply)),
            (dll.vayun_touches, (rect, rect)),
            (dll.vayun_identity, (c.POINTER(_Screen), c.POINTER(_Target), number, number, reply)),
        ):
            func.argtypes, func.restype = args, c.c_int32
    except AttributeError as error:
        raise Unreadable("Incomplete Windows guard library") from error
    return dll


def check_native():
    _native()


def _size(size):
    if len(size) != 2 or not all(type(v) is int and 1 <= v <= 32768 for v in size):
        raise Unreadable("Invalid observation dimensions")
    return _SIZE(*size)


@dataclass(frozen=True)
class Grid:
    columns: int
    rows: int
    means: bytes

    def packed(self):
        return _Map(_Buffer(self.means), self.columns, self.rows)


def grid(image, content):
    w, h = _size(content)
    buf = c.create_string_buffer(max(1, w // 32) * max(1, h // 32))
    _, result = pixels._call(_native().vayun_grid, pixels._image(image), w, h, buf, len(buf))
    if result.count != len(buf):
        raise Unreadable("Incomplete comparison grid")
    return Grid(result.rect[2], result.rect[3], buf.raw)


def _patch(op, before, after, area):
    return pixels._call(_native().vayun_patch, op, before.packed(), after.packed(), c.byref(pixels._rect(area)))


def differing(one, other):
    code, result = _patch(0, one, other, (0, 0, 0, 0))
    return None if code else result.count


def outside(reference, now, area):
    code, result = _patch(1, reference, now, area)
    if code == 0:
        return None
    if code == 1:
        return "the window changed size"
    if code == 2:
        m, n = result.rect[2:]
        return f"{m} of {n} parts of the window around the area changed (a dialog or another page)"
    if code == 3:
        return "something wide or tall appeared around the area (a dialog, a bar or another page)"
    raise Unreadable("Invalid area result")


def over(before, now, area):
    code, result = _patch(2, before, now, area)
    if code == 0:
        return None
    if code == 1:
        return "the window changed size"
    if code == 4:
        m, n = result.rect[2:]
        return f"something covering {m} of the area's {n} parts appeared over it"
    raise Unreadable("Invalid cover result")


def _pack(lines, *, region=False):
    if len(lines) > _MAX_LINES:
        raise Unreadable("Too many labels")
    data = bytearray()
    for text, box in lines:
        flags = 0
        if region:
            flags = int(any(c.isalnum() for c in text)) + 2 * int(any(c.isdigit() for c in text))
            text = _norm(text)
        normal, masked = text.encode("utf-8"), _kind(text).encode("utf-8")
        if max(len(normal), len(masked)) > 65536:
            raise Unreadable("Oversize label")
        data += _HEADER.pack(*box, len(normal), len(masked), flags)
        data += normal
        data += masked
        if len(data) > 4 * 1024 * 1024:
            raise Unreadable("Oversize text observation")
    return bytes(data)


def wordy(text):
    return any(ch.isalpha() for ch in text)


def placed_lines_in(lines, area):
    lines = tuple(lines)
    if not lines:
        return []
    if len(lines) > _MAX_LINES:
        raise Unreadable("Too many text boxes")
    boxes = (pixels._Rect * len(lines))(*(pixels._rect(box) for _, box in lines))
    mask = (c.c_uint8 * len(boxes))()
    if _native().vayun_placed(boxes, len(boxes), c.byref(pixels._rect(area)), mask) != 0:
        raise Unreadable("Line placement failed")
    return [(text, tuple(box)) for (text, box), keep in zip(lines, mask) if keep]


def lines_in(lines, area):
    return [text for text, _ in placed_lines_in(lines, area)]


def new_text(reference, now):
    current = tuple(now)
    code, result = pixels._call(_native().vayun_new_text, _Buffer(_pack(reference, region=True)),
                                _Buffer(_pack(current, region=True)))
    if code == 0:
        return None
    return f"new text appeared in the area ({current[result.count][0][:40]!r})"


def buttons_corner(content, scale, system=None):
    platform = {"win32": 1, "darwin": 2, "linux": 3}.get(system or sys.platform, 0)
    code, result = pixels._call(_native().vayun_corner, *_size(content), scale, platform)
    return tuple(result.rect) if code else None


def touches(a, b):
    if b is None:
        return False
    value = _native().vayun_touches(c.byref(pixels._rect(a)), c.byref(pixels._rect(b)))
    if value < 0:
        raise Unreadable("Corner check failed")
    return value == 1


@dataclass(frozen=True)
class Control:
    box: Box
    text: str
    lines: bytes
    look: Look
    size: tuple[int, int]

    def describe(self):
        return f"the text {quoted(self.text)}" if self.text else "no text"


def _screen(view, lines):
    return _Screen(_size((view.frame.width, view.frame.height)), _size(view.content), view.scale, _Buffer(lines))


def control(view, x, y):
    lines = _pack(view.lines)
    _, result = pixels._call(_native().vayun_identity, c.byref(_screen(view, lines)), None, x, y)
    box = tuple(result.rect)
    label = view.lines[result.count - 1][0] if result.count else ""
    kept = pixels.look(view.image, box, view.content)
    if kept is None:
        return "the target is too near the window's edge to keep its look"
    return Control(box, label, lines, kept, (view.frame.width, view.frame.height))


def differs(kept, view, x, y, measured):
    current = _screen(view, _pack(view.lines))
    original = _Target(_size(kept.size), pixels._rect(kept.box),
                       _Buffer(kept.text.encode("utf-8")), _Buffer(kept.lines))
    code, result = pixels._call(_native().vayun_identity, c.byref(current), c.byref(original), x, y)
    if result.score >= 0:
        measured["overlap"] = result.score
    if result.tone >= 0:
        measured["window_share"] = result.tone
    if code == 1:
        return f"the window's picture changed size from {kept.size[0]}x{kept.size[1]}"
    if code == 2:
        return f"the point ({x:g}, {y:g}) is off the control agreed to"
    if code == 3:
        return "the control there is not where the agreed one was"
    if code == 4:
        text = view.lines[result.count - 1][0] if result.count else ""
        now = f"the text {quoted(text)}" if text else "no text"
        return f"there is now {now} under the point, not {kept.describe()}"
    if code == 5:
        return "the text beside it changed (another row or item)"
    if code == 6:
        return "most of the window's text changed (another page or dialog)"
    if code:
        raise Unreadable("Invalid target comparison")
    looks = pixels.compare_look(kept.look, view.image)
    measured["shape"], measured["tone"] = looks.shape, looks.tone
    if not looks.same:
        return "it no longer looks the same (pressed, selected, or another control)"
    return None
