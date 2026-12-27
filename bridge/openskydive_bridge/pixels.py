"""Comparing two pictures of one window: did the pixels around a point change, and where.

Pure image differencing for local checks; nothing here knows about colours, layouts or targets.
It is PR #6's change gate (``streams/gate.py``) rebuilt on Pillow, which the driver already
depends on, so no array library is needed.

What counts as a change is measured in the picture's own pixels, not as a share of the window:
a checkbox of 22 pt is about 30 delivered pixels a side however large its window is, so a box or
threshold that grows with the window misses it. The box is a fixed size around the point, and
a change is at least ``MIN_PIXELS`` changed pixels spread over at least ``MIN_SIDE`` pixels each
way, so a blinking text caret (one or two pixels wide) is not one.

The box is small (25 px a side, about 18 pt on Retina): what changed must be under the point.
A focus ring drawn around the control, or a spinner or tooltip beside it, is outside the box
and does not count, since it says nothing about whether the click did what it was for. A tick
in a 22 pt checkbox, an icon that changes colour or a selection behind a row is under the
point. The other side: a click whose only effect is away from the point (a menu that opens
below a button that does not change itself) is seen as no change. The delivered pictures are
PNG, without compression noise, so a small difference per channel already counts: a light
selection colour (white to #e8f0fe differs by 23) is seen.
"""

# The Windows bundle supplies the same interface using native/vision.
from .appearance import Box, Look, compare as compare_look, look
from .color_block import Block, Why, agreed, changed, find, grow, matches, only
from .pixel_types import (CHANNEL_THRESHOLD, MIN_PIXELS, MIN_SIDE, RADIUS, Change,
                          Unreadable, box_around, decode)

__all__ = ["Box", "Look", "compare_look", "look", "Block", "Why", "agreed", "changed",
           "find", "grow", "matches", "only", "Change", "Unreadable", "box_around", "decode",
           "compare", "RADIUS", "CHANNEL_THRESHOLD", "MIN_PIXELS", "MIN_SIDE"]


def compare(before, after, box: tuple[int, int, int, int] | None = None, *,
            threshold: int = CHANNEL_THRESHOLD, min_pixels: int = MIN_PIXELS, min_side: int = MIN_SIDE) -> Change:
    """How much of ``box`` (the whole picture without one) changed between two RGB images.

    Pictures of different sizes cannot be compared pixel for pixel (the window was resized, or
    delivered at another scale): ``comparable`` is False and nothing counts as changed.
    """
    from PIL import ImageChops

    if before.size != after.size:
        return Change(False, 0.0, None, comparable=False)
    if box is not None:
        before, after = before.crop(box), after.crop(box)
    x0, y0 = (box[0], box[1]) if box is not None else (0, 0)
    width, height = after.size
    total = width * height
    if total == 0:
        return Change(False, 0.0, None)
    red, green, blue = ImageChops.difference(before, after).split()
    largest = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    mask = largest.point(lambda value: 255 if value > threshold else 0)
    count = mask.histogram()[255]
    share = count / total
    found = mask.getbbox()
    bbox = None if found is None else (found[0] + x0, found[1] + y0, found[2] + x0, found[3] + y0)
    spread = found is not None and min(found[2] - found[0], found[3] - found[1]) >= min_side
    return Change(count >= min_pixels and spread, share, bbox, count)
