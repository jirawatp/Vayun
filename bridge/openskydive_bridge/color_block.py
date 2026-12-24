"""What watch_and_click's area mode clicks: a solid block of one colour, the one the user agreed to.

The local model's score cannot tell the target from what looks like it, so in the area mode every
click is held to what the user saw when asked (the swatch and size from the first candidate):

* the block is grown from the point over pixels within ``TOLERANCE`` of the point's colour, inside
  a box it may not outgrow (``grow``); a block that reaches that box is too big;
* the block's whole box must be **even** (a button with words or an icon on it is not: each
  channel's spread over the box at most ``SPREAD``), of the **swatch's colour** (each channel's
  median within ``COLOUR`` of it: a dimming overlay changes it), of the **same size** (each side
  within ``SIZE`` of the agreed one, at least ``SIZE_PX``), and **without a text line** in it.

Pillow compares the colours inside the search box. The flood fill visits whole runs of neighbouring
pixels instead of queueing each pixel in Python.
"""

from collections.abc import Iterator
from dataclasses import dataclass

from PIL import Image, ImageChops, ImageOps, ImageStat

TOLERANCE = 24  # per channel, from the point's colour, for a pixel to be in the block
SPREAD = 18.0  # per channel standard deviation over the block's box
COLOUR = 30  # per channel, the block's median from the swatch
SIZE = 0.15  # each side within this share of the agreed one
SIZE_PX = 2  # and at least this many px
MIN_SIDE = 6  # px: smaller is not a block that can be told
MAX_SHARE = 0.25  # of the area: a larger block is not a target

Box = tuple[int, int, int, int]  # left, top, right, bottom in picture px; right and bottom excluded


class Why(str):
    """Why a point is not a block of the agreed kind: the text says it (it may quote the window's text), ``code``
    names it without any of the window's text, for the run log."""

    code: str

    def __new__(cls, text: str, code: str) -> "Why":
        why = super().__new__(cls, text)
        why.code = code
        return why


@dataclass(frozen=True)
class Block:
    box: Box
    colour: tuple[int, int, int]  # median
    spread: float  # the largest channel's standard deviation over the box

    @property
    def size(self) -> tuple[int, int]:
        return self.box[2] - self.box[0], self.box[3] - self.box[1]

    @property
    def middle(self) -> tuple[int, int]:
        return (self.box[0] + self.box[2]) // 2, (self.box[1] + self.box[3]) // 2

    def describe(self) -> str:
        width, height = self.size
        r, g, b = self.colour
        return f"a block of about {width}x{height} px of colour #{r:02x}{g:02x}{b:02x}"


def grow(image, x: int, y: int, bound: Box) -> Block | Why:
    """The block of the point's colour around (x, y), not outgrowing ``bound``; or why there is none."""
    left, top, right, bottom = bound
    if not (left <= x < right and top <= y < bottom):
        return Why("the point is outside the area", "outside_area")
    # Include one pixel beyond the bound to distinguish a block touching it from a block crossing it.
    # A separate zero border stops the row searches at the edges of the actual picture.
    ox, oy = max(0, left - 1), max(0, top - 1)
    crop = image.crop((ox, oy, min(image.width, right + 1), min(image.height, bottom + 1)))
    mask = _near_mask(crop, image.getpixel((x, y))[:3])
    stride = mask.width
    remaining = bytearray(mask.tobytes())
    ox -= 1  # origin of the padded mask, in window coordinates
    oy -= 1
    start = (y - oy) * stride + x - ox
    spans = [(start, start + 1)]
    x0, y0, x1, y1 = x, y, x + 1, y + 1
    while spans:
        start, stop = spans.pop()
        # Only runs overlapping the parent span are connected (never diagonals). Clear each
        # whole run on first visit, even when the next row splits and then rejoins it.
        while (point := remaining.find(1, start, stop)) != -1:
            lo = remaining.rfind(0, 0, point) + 1
            hi = remaining.find(0, point)
            row, col = divmod(lo, stride)
            px, py = ox + col, oy + row
            end = px + hi - lo
            if px < left or end > right or not top <= py < bottom:
                return Why("the block of the point's colour is larger than a target can be here", "too_large")
            x0, y0 = min(x0, px), min(y0, py)
            x1, y1 = max(x1, end), max(y1, py + 1)
            remaining[lo:hi] = bytes(hi - lo)
            spans.append((lo - stride, hi - stride))
            spans.append((lo + stride, hi + stride))
            start = hi
    box = (x0, y0, x1, y1)
    if box[2] - box[0] < MIN_SIDE or box[3] - box[1] < MIN_SIDE:
        return Why("the point is on something too small to be told by its colour", "too_small")
    crop = image.crop(box).convert("RGB")
    stat = ImageStat.Stat(crop)
    return Block(box, tuple(int(v) for v in stat.median), max(stat.stddev))


def _near_mask(crop, seed):
    """One where every RGB channel is within tolerance of the seed, zero elsewhere and around the edges."""
    if crop.mode != "RGB":
        crop = crop.convert("RGB")
    red, green, blue = ImageChops.difference(crop, Image.new("RGB", crop.size, seed)).split()
    largest = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    mask = largest.point([1] * (TOLERANCE + 1) + [0] * (255 - TOLERANCE))
    return ImageOps.expand(mask, border=1, fill=0)


def agreed(image, x: int, y: int, area: Box, lines) -> Block | Why:
    """The first candidate's block, to show the user and hold every click to; or why it is not one."""
    width, height = area[2] - area[0], area[3] - area[1]
    block = grow(image, x, y, area)
    if isinstance(block, str):
        return PAST_EDGE if getattr(block, "code", None) == "too_large" else block  # grown up to the area's edge
    w, h = block.size
    if w * h > MAX_SHARE * width * height:
        return Why("the block at the point fills too much of the area to be a target", "too_large")
    why = _not_solid(block, lines)
    return why if why is not None else block


# The block at the point runs over the area's edge: it may be a target the area cuts off (a region a column short).
# Only the reason differs from "too_large"; it is not clicked either way.
PAST_EDGE = Why("the block of the point's colour runs past the area's edge", "past_edge")


def _past_edge(image, x: int, y: int, area: Box, kept: Block) -> Why | None:
    """``PAST_EDGE`` when the block at (x, y) grew too large only because the area cut it: grown without the area,
    it is a block of the agreed size that crosses the area's edge. Else None."""
    whole = grow(image, x, y, _reach(kept, x, y, (0, 0, image.width, image.height)))
    if isinstance(whole, str) or _other_size(whole, kept):
        return None
    box = whole.box
    inside = area[0] <= box[0] and area[1] <= box[1] and box[2] <= area[2] and box[3] <= area[3]
    return None if inside else PAST_EDGE


def _reach(kept: Block, x: int, y: int, within: Box) -> Box:
    """The box a block of the agreed size around (x, y) may grow in, with room to show it is larger, inside ``within``."""
    w, h = kept.size
    reach_x, reach_y = int(w * (1 + SIZE)) + SIZE_PX + 1, int(h * (1 + SIZE)) + SIZE_PX + 1
    return (max(within[0], x - reach_x), max(within[1], y - reach_y), min(within[2], x + reach_x + 1),
            min(within[3], y + reach_y + 1))


def _other_size(block: Block, kept: Block) -> bool:
    """Whether a side differs from the agreed one by more than ``SIZE`` of it (and ``SIZE_PX``)."""
    (bw, bh), (w, h) = block.size, kept.size
    return abs(bw - w) > max(SIZE * w, SIZE_PX) or abs(bh - h) > max(SIZE * h, SIZE_PX)


def _other_colour(pixel: tuple[int, ...], swatch: tuple[int, int, int]) -> bool:
    """Compare RGB only, without allocating a slice and generator for every sampled pixel."""
    return (abs(pixel[0] - swatch[0]) > COLOUR or abs(pixel[1] - swatch[1]) > COLOUR
            or abs(pixel[2] - swatch[2]) > COLOUR)


def matches(image, x: int, y: int, area: Box, kept: Block, lines) -> Block | Why:
    """The block at (x, y) when it is the agreed kind (even, same colour, same size, no text), else what differs."""
    block = grow(image, x, y, _reach(kept, x, y, area))
    if isinstance(block, str):
        return _past_edge(image, x, y, area, kept) or block
    why = _mismatch(block, kept, lines)
    return why if why is not None else block


def _mismatch(block: Block, kept: Block, lines) -> Why | None:
    """The same checks for a single candidate and every block in an area search."""
    if _other_colour(block.colour, kept.colour):
        return Why(f"the colour there (#{bytes(block.colour).hex()}) is not the agreed one (#{bytes(kept.colour).hex()})",
                   "other_colour")
    if _other_size(block, kept):
        (bw, bh), (w, h) = block.size, kept.size
        return Why(f"the block there is {bw}x{bh} px, not about {w}x{h} px as agreed", "other_size")
    return _not_solid(block, lines)


def _not_solid(block: Block, lines) -> Why | None:
    if block.spread > SPREAD:
        return Why("the block is not of one even colour (words or an icon may be on it)", "uneven")
    for text, box in lines:
        if box[0] < block.box[2] and block.box[0] < box[2] and box[1] < block.box[3] and block.box[1] < box[3]:
            return Why(f"there is text on the block ({text[:40]!r})", "text_on_block")
    return None


def changed(image, kept: Block) -> bool:
    """Whether the block's place no longer shows it: another colour there, not even any more, or a block of
    another size (grown from its middle: a side off by more than ``SIZE``, or no block that can be told)."""
    crop = image.crop(kept.box).convert("RGB")
    stat = ImageStat.Stat(crop)
    colour = tuple(int(v) for v in stat.median)
    if _other_colour(colour, kept.colour) or max(stat.stddev) > SPREAD:
        return True
    x, y = (kept.box[0] + kept.box[2]) // 2, (kept.box[1] + kept.box[3]) // 2
    block = grow(image, x, y, _reach(kept, x, y, (0, 0, image.width, image.height)))
    return isinstance(block, str) or _other_size(block, kept)


def find(image, area: Box, kept: Block, lines) -> Block | None:
    """A block of the agreed kind anywhere in the area, or None."""
    return next(_each(image, area, kept, lines), None)


def only(image, area: Box, kept: Block, lines) -> Block | None:
    """The block of the agreed kind in the area when there is exactly one, else None."""
    found = _each(image, area, kept, lines)
    first = next(found, None)
    return first if first is not None and next(found, None) is None else None


def _each(image, area: Box, kept: Block, lines) -> Iterator[Block]:
    """The blocks of the agreed kind in the area (tested at points no farther apart than half its shorter side, so
    every such block holds one). Points already in a block looked at are skipped."""
    step = max(1, min(kept.size) // 2)
    pixels = image.load()
    looked: list[Box] = []
    for y in range(area[1], area[3], step):
        for x in range(area[0], area[2], step):
            if _other_colour(pixels[x, y], kept.colour):
                continue
            if any(b[0] <= x < b[2] and b[1] <= y < b[3] for b in looked):
                continue
            # Keep the box even on a mismatch. A failed grow always rejects this seed.
            # Only matches() needs the extra grow to explain a past-edge refusal.
            block = grow(image, x, y, _reach(kept, x, y, area))
            if isinstance(block, str):
                continue
            looked.append(block.box)
            if _mismatch(block, kept, lines) is None:
                yield block
