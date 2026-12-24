"""Time only the colour check on synthetic pictures. No screen access, models or input.

Run from the repository root with bridge/.venv/bin/python qa/bench_color_block.py.
Numbers are median milliseconds per candidate, not desktop click rates.
"""

import platform
import sys
from collections import deque
from pathlib import Path
from random import Random
from statistics import median
from timeit import Timer

from PIL import Image, ImageStat

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from openskydive_bridge.color_block import MIN_SIDE, TOLERANCE, Block, Box, Why, _reach, grow


# The original flood fill from openSkydive v0.3.0, kept here solely for the comparison.
def original(image, x: int, y: int, bound: Box) -> Block | Why:
    """The block of the point's colour around (x, y), not outgrowing ``bound``; or why there is none."""
    left, top, right, bottom = bound
    if not (left <= x < right and top <= y < bottom):
        return Why("the point is outside the area", "outside_area")
    pixels = image.load()
    seed = pixels[x, y][:3]
    seen = {(x, y)}
    queue = deque([(x, y)])
    x0 = x1 = x
    y0 = y1 = y
    while queue:
        px, py = queue.popleft()
        for nx, ny in ((px + 1, py), (px - 1, py), (px, py + 1), (px, py - 1)):
            if (nx, ny) in seen:
                continue
            if not (left <= nx < right and top <= ny < bottom):
                if _near(pixels[nx, ny][:3] if 0 <= nx < image.width and 0 <= ny < image.height else None, seed):
                    return Why("the block of the point's colour is larger than a target can be here", "too_large")
                continue
            if _near(pixels[nx, ny][:3], seed):
                seen.add((nx, ny))
                queue.append((nx, ny))
                x0, x1, y0, y1 = min(x0, nx), max(x1, nx), min(y0, ny), max(y1, ny)
    box = (x0, y0, x1 + 1, y1 + 1)
    if box[2] - box[0] < MIN_SIDE or box[3] - box[1] < MIN_SIDE:
        return Why("the point is on something too small to be told by its colour", "too_small")
    crop = image.crop(box).convert("RGB")
    stat = ImageStat.Stat(crop)
    return Block(box, tuple(int(v) for v in stat.median), max(stat.stddev))


def _near(colour, seed) -> bool:
    return colour is not None and all(abs(a - b) <= TOLERANCE for a, b in zip(colour, seed))


def check_equivalence():
    """Compare both the block statistics and the refusal codes on irregular, clipped regions."""
    rng = Random(42)
    for i in range(2500):
        w, h = rng.randint(8, 32), rng.randint(8, 32)
        mode = rng.choice(["RGB", "RGBA"])
        image = Image.new(mode, (w, h))
        base = tuple(rng.randint(25, 230) for _ in range(3))
        density = rng.random()
        palette = [tuple(c + rng.randint(-24, 24) for c in base) for _ in range(7)]
        image.putdata([(rng.choice(palette) if rng.random() < density else (0, 0, 0))
                       + ((rng.randint(0, 255),) if mode == "RGBA" else ()) for _ in range(w * h)])
        x, y = rng.randrange(w), rng.randrange(h)
        clipped = (rng.randrange(x + 1), rng.randrange(y + 1), rng.randint(x + 1, w), rng.randint(y + 1, h))
        for bound in ((0, 0, w, h), clipped):
            a, b = original(image, x, y, bound), grow(image, x, y, bound)
            if a != b or getattr(a, "code", None) != getattr(b, "code", None):
                raise AssertionError((i, bound, a, b))
    print("5,000 seeded RGB/RGBA cases matched v0.3.0, including refusal codes")


def main():
    print(f"Python {platform.python_version()}, Pillow {Image.__version__}, {platform.machine()}")
    check_equivalence()
    print("Synthetic square    v0.3.0 ms    current ms    speedup")
    for side in (16, 32, 64):
        image = Image.new("RGB", (640, 640), (225, 225, 225))
        box = (300, 300, 300 + side, 300 + side)
        image.paste((47, 107, 255), box)
        point = 300 + side // 2
        area = (0, 0, *image.size)
        kept = original(image, point, point, area)
        bound = _reach(kept, point, point, area)  # same size limit as matches()
        assert grow(image, point, point, bound) == original(image, point, point, bound) == kept
        timers = [Timer(lambda fn=fn: fn(image, point, point, bound)) for fn in (original, grow)]
        times = [[], []]
        for i in range(7):
            for j in (i % 2, 1 - i % 2):
                times[j].append(timers[j].timeit(number=20) * 1000 / 20)
        before, after = map(median, times)
        print(f"{side:>5} x {side:<6} {before:>11.3f} {after:>13.3f} {before/after:>9.2f}x")


if __name__ == "__main__":
    main()
