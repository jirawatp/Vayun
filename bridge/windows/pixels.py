"""Windows bundle adapter. The image tests themselves live in native/vision.

Use only the DLL built with this package. Never retry a failed check with
another backend. ctypes holds a reference to each byte string until the
synchronous call returns. The pixel routines receive no text. The separate
control guard passes normalized labels for comparison in this process.
"""

import ctypes as c
from functools import cache
from pathlib import Path

from .pixel_types import (CHANNEL_THRESHOLD, MIN_PIXELS, MIN_SIDE, RADIUS, Block, Box, Change, Compared,
                          Look, Unreadable, Why, box_around, decode)

__all__ = ["Box", "Look", "compare_look", "look", "Block", "Why", "agreed", "changed",
           "find", "grow", "matches", "only", "Change", "Unreadable", "box_around", "decode",
           "compare", "RADIUS", "CHANNEL_THRESHOLD", "MIN_PIXELS", "MIN_SIDE", "check_native"]

_Rect = c.c_int32 * 4
_Colour = c.c_uint8 * 3
_MAX_PIXELS = 16 * 1024 * 1024


class _Image(c.Structure):
    _fields_ = [("data", c.c_char_p), ("length", c.c_size_t), ("width", c.c_uint32), ("height", c.c_uint32)]


class _Reply(c.Structure):
    _fields_ = [("rect", _Rect), ("rgb", _Colour), ("count", c.c_uint32),
                ("score", c.c_double), ("tone", c.c_double)]


@cache
def _native():
    path = Path(__file__).resolve().with_name("vayun_vision.dll")
    if not path.is_file() or path.is_symlink():
        raise Unreadable("Missing Windows image checks")
    try:
        # Load DLL dependencies from System32 only. Never search the current directory.
        dll = c.CDLL(str(path), winmode=0x800)
        rect, reply, u32, i32, length = c.POINTER(_Rect), c.POINTER(_Reply), c.c_uint32, c.c_int32, c.c_size_t
        dll.vayun_vision_abi.argtypes = ()
        dll.vayun_vision_abi.restype = u32
        if dll.vayun_vision_abi() != 2:
            raise Unreadable("Incompatible Windows image checks")
        for func, args in (
            (dll.vayun_diff, (_Image, _Image, u32, u32, u32)),
            (dll.vayun_look, (_Image, rect, u32, u32, c.c_void_p, length)),
            (dll.vayun_compare_look, (_Image, rect, c.c_char_p, length)),
            (dll.vayun_block, (u32, _Image, i32, i32, rect, reply, rect, length)),
        ):
            func.argtypes = (*args, reply)
            func.restype = i32
    except (OSError, AttributeError) as error:
        raise Unreadable("Unavailable Windows image checks") from error
    return dll


def check_native():
    _native()


def _image(image):
    w, h = image.size
    if not (0 < w <= 32768 and 0 < h <= 32768 and w * h <= _MAX_PIXELS):
        raise Unreadable("Invalid image size")
    data = (image if image.mode == "RGB" else image.convert("RGB")).tobytes()
    return _Image(data, len(data), w, h)


def _rect(box):
    if len(box) != 4 or not all(type(v) is int and -(2 ** 31) <= v < 2 ** 31 for v in box):
        raise Unreadable("Invalid image bounds")
    return _Rect(*box)


def _call(function, *args):
    answer = _Reply()
    code = function(*args, c.byref(answer))
    if code < 0:
        raise Unreadable("Windows image check failed")
    return code, answer


def compare(before, after, box=None, *, threshold=CHANNEL_THRESHOLD, min_pixels=MIN_PIXELS, min_side=MIN_SIDE):
    if before.size != after.size:
        return Change(False, 0.0, None, comparable=False)
    x, y = 0, 0
    if box is not None:
        x, y, right, bottom = _rect(box)
        if not (0 <= x <= right <= before.width and 0 <= y <= bottom <= before.height):
            raise Unreadable("Invalid comparison area")
        before, after = before.crop(box), after.crop(box)
    total = before.width * before.height
    if not total:
        return Change(False, 0.0, None)
    if not all(type(v) is int and 0 <= v < 2 ** 32 for v in (threshold, min_pixels, min_side)):
        raise Unreadable("Invalid change thresholds")
    code, result = _call(_native().vayun_diff, _image(before), _image(after), threshold, min_pixels, min_side)
    l, t, r, b = result.rect
    return Change(code == 1, result.count / total, (l+x, t+y, r+x, b+y) if result.count else None, result.count)


def _crop(image, box, margin):
    # Restrict transfer to the control plus all pixels that the filter and
    # its translation search can possibly use. Keep real window coordinates.
    l, t, r, b = _rect(box)
    x, y = max(l - margin, 0), max(t - margin, 0)
    end_x, end_y = min(image.width, r + margin), min(image.height, b + margin)
    if x >= end_x or y >= end_y:
        return None
    if (end_x - x) * (end_y - y) > _MAX_PIXELS:
        raise Unreadable("Control is too large")
    return x, y, _rect((l-x, t-y, r-x, b-y)), _image(image.crop((x, y, end_x, end_y)))


def look(image, box, limit=None):
    crop = _crop(image, box, 5)
    if crop is None:
        return None
    x, y, rect, rgb = crop
    width, height = limit or image.size
    if (width <= x or height <= y or min(width - 1, box[2] + 4) >= image.width
            or min(height - 1, box[3] + 4) >= image.height):
        return None
    buf = c.create_string_buffer(rgb.width * rgb.height + 48)
    code, result = _call(_native().vayun_look, rgb, c.byref(rect), min(width-x, rgb.width),
                         min(height-y, rgb.height), buf, len(buf))
    if not code:
        return None
    l, t, r, b = result.rect
    n = result.count - 48
    return Look((l+x, t+y, r+x, b+y), buf[:n], buf[n:n+48])


def compare_look(kept, image):
    crop = _crop(image, kept.box, 4)
    if crop is None:
        return Compared(False, None, None)
    _, _, rect, rgb = crop
    saved = kept.edges + kept.tone
    code, result = _call(_native().vayun_compare_look, rgb, c.byref(rect), saved, len(saved))
    return Compared(code == 2, result.score if code else None, result.tone if code else None)


def _block(op, image, area, x=0, y=0, kept=None, lines=()):
    if any(type(v) is not int or not -(2 ** 31) <= v < 2 ** 31 for v in (x, y)):
        raise Unreadable("Invalid target")
    bounds = _rect(area)
    original = None
    if kept is not None:
        original = _Reply(_rect(kept.box), _Colour(*kept.colour), 0, kept.spread)
    lines = tuple(lines)
    if len(lines) > 65536:
        raise Unreadable("Too many text lines")
    boxes = (_Rect * len(lines))(*(_rect(box) for _, box in lines)) if lines else None
    code, answer = _call(_native().vayun_block, op, _image(image), x, y, c.byref(bounds),
                         c.byref(original) if original is not None else None, boxes, len(boxes) if boxes is not None else 0)
    if op == 3:
        return code == 1
    if code == 0 and op in (4, 5):
        return None
    if code == 1:
        return Block(tuple(answer.rect), tuple(answer.rgb), answer.score)
    if code == 2:
        return Why("the point is outside the area", "outside_area")
    if code == 3:
        text = ("the block at the point fills too much of the area to be a target" if op == 1
                else "the block of the point's colour is larger than a target can be here")
        return Why(text, "too_large")
    if code == 4:
        return Why("the point is on something too small to be told by its colour", "too_small")
    if code == 5:
        return Why("the block of the point's colour runs past the area's edge", "past_edge")
    if code == 6:
        return Why(f"the colour there (#{bytes(answer.rgb).hex()}) is not the agreed one (#{bytes(kept.colour).hex()})",
                   "other_colour")
    if code == 7:
        w, h = kept.size
        return Why(f"the block there is {answer.rect[2]}x{answer.rect[3]} px, not about {w}x{h} px as agreed",
                   "other_size")
    if code == 8:
        return Why("the block is not of one even colour (words or an icon may be on it)", "uneven")
    if code == 9:
        return Why(f"there is text on the block ({lines[answer.count][0][:40]!r})", "text_on_block")
    raise Unreadable("Unknown image check result")


def grow(image, x, y, bound):
    return _block(0, image, bound, x, y)


def agreed(image, x, y, area, lines):
    return _block(1, image, area, x, y, lines=lines)


def matches(image, x, y, area, kept, lines):
    return _block(2, image, area, x, y, kept, lines)


def changed(image, kept):
    return _block(3, image, (0, 0, *image.size), kept=kept)


def find(image, area, kept, lines):
    return _block(4, image, area, kept=kept, lines=lines)


def only(image, area, kept, lines):
    return _block(5, image, area, kept=kept, lines=lines)
