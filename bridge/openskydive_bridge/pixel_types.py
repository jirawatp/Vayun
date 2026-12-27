"""Shared value types and image decoding for the agent's window checks."""

from dataclasses import dataclass
from io import BytesIO

# A pixel counts as changed when one of its channels differs by more than this (0-255).
CHANNEL_THRESHOLD = 10
# A region changed when at least this many of its pixels did, over at least MIN_SIDE px each way.
MIN_PIXELS = 16
MIN_SIDE = 4
# The box around a point: this many pixels on each side of it.
RADIUS = 12


class Unreadable(ValueError):
    """The bytes are not a picture Pillow can read, or Pillow is not there."""


@dataclass(frozen=True)
class Change:
    changed: bool
    share: float  # of the compared region's pixels
    bbox: tuple[int, int, int, int] | None  # (x0, y0, x1, y1) of what changed, in the window's pixels
    pixels: int = 0  # how many changed
    comparable: bool = True  # False: the pictures differ in size, so nothing can be said

    def describe(self) -> str:
        if not self.comparable:
            return "the pictures differ in size"
        if self.changed:
            x0, y0, x1, y1 = self.bbox
            return f"{self.pixels} pixels changed over {x1 - x0}x{y1 - y0} px"
        return f"only {self.pixels} pixels changed" if self.pixels else "no pixel changed"


def decode(data: bytes):
    """A PNG or JPEG as an RGB Pillow image."""
    try:
        from PIL import Image, UnidentifiedImageError
    except ModuleNotFoundError as error:
        raise Unreadable("Pillow is not installed") from error
    try:
        with Image.open(BytesIO(data)) as image:
            return image.convert("RGB")
    except (UnidentifiedImageError, OSError, ValueError) as error:
        raise Unreadable(f"not a picture: {type(error).__name__}") from error


def box_around(x: float, y: float, width: int, height: int, radius: int = RADIUS) -> tuple[int, int, int, int]:
    """The region a check at (x, y) looks at, kept inside a width x height picture."""
    return (
        max(0, int(x) - radius),
        max(0, int(y) - radius),
        min(width, int(x) + radius + 1),
        min(height, int(y) + radius + 1),
    )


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


@dataclass(frozen=True)
class Look:
    box: Box  # the crop, padded and kept inside the picture
    edges: object  # greyscale edges of the crop (image or packed bytes)
    tone: object  # RGB, 4 x 4


@dataclass(frozen=True)
class Compared:
    same: bool
    shape: float | None  # None when the crop no longer fits in the picture
    tone: float | None
