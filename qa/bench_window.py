"""The test window of qa/phase_bench.py: opening it, telling it what to show, and finding that in a picture again.

The window itself is qa/bench-window/main.rs. It is the only window a build is ever asked to look at.
"""

import asyncio
from io import BytesIO
from pathlib import Path
import subprocess
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
APP = "vayun-bench-window"
EXE = ROOT / f"build/bench-window/release/{APP}.exe"
BUILD = "cargo build --release --locked --manifest-path qa/bench-window/Cargo.toml --target-dir build/bench-window"
LABELS = ("Harbor", "Lantern", "Meadow", "Orchard", "Pepper", "Quarry", "Ribbon", "Saddle", "Thunder", "Velvet")
GREEN, RED = (0, 191, 165), (255, 98, 91)
NUMBERS = 2**16
# How long the kit waits for a click, in looks a second apart, and how long the hand may take to leave the mouse.
CLICK_S, CLICK_GAP_S, CALM_S = 90, 1, 2


def _box(image, color):
    """Where this color is in the picture, give or take what a format or a smaller size does to it."""
    from PIL import Image, ImageChops

    far = ImageChops.difference(image, Image.new("RGB", image.size, color)).point(lambda value: 255 * (value <= 12))
    red, green, blue = far.split()
    return ImageChops.multiply(ImageChops.multiply(red, green), blue).getbbox()


def number(picture):
    """The number that the strip shows in this picture, or None when it does not hold a whole one."""
    from PIL import Image

    with Image.open(BytesIO(picture)) as opened:
        image = opened.convert("RGB")
    first, last = _box(image, GREEN), _box(image, RED)
    if not first or not last:
        return None
    start, end = ((box[0] + box[2]) / 2 for box in (first, last))
    top, height = first[1], first[3] - first[1]
    rows = [[sum(image.getpixel((int(start + (end - start) * at / 17), int(top + height * row / 4)))) > 382
             for at in range(1, 17)] for row in (1, 3)]
    if any(upper is lower for upper, lower in zip(*rows)):
        return None
    return sum(bit << (15 - at) for at, bit in enumerate(rows[0]))


def now_ms():
    """The clock of the computer that the window reads too."""
    return perf_counter_ns() // 1_000_000


def age_ms(shown, now):
    """How old a picture was at this moment, by the clock that the window painted into it."""
    return (now - shown) % NUMBERS


class BenchWindow:
    """One window for a whole session: Windows lets it come to the front again after a person clicked it once."""

    def __init__(self, refused, argv=(EXE,)):
        self.refused, self.argv, self.process = refused, argv, None

    @property
    def pid(self):
        return self.process.pid

    async def _answer(self):
        try:
            answer = await asyncio.wait_for(self.process.stdout.readline(), 15)
        except TimeoutError:
            answer = b""
        if not answer:
            raise self.refused("The test window is gone")
        return answer.strip() == b"front"

    async def tell(self, words):
        """Returns once the screen shows it. The answer is whether the window is in front."""
        try:
            self.process.stdin.write(f"{words}\n".encode())
            await self.process.stdin.drain()
        except ConnectionError:
            pass  # Its answer will be missing too.
        return await self._answer()

    async def front(self):
        """In front, by itself or with the help of the person."""
        if self.process is None:
            self.process = await asyncio.create_subprocess_exec(
                *map(str, self.argv), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            await self._answer()
        if await self.tell("front"):
            return
        print('Click once into the window "Vayun bench window". Then leave the mouse and the keyboard alone.', flush=True)
        for _ in range(CLICK_S):
            await asyncio.sleep(CLICK_GAP_S)
            if await self.tell("front"):
                await asyncio.sleep(CALM_S)  # Vayun would pause for a hand that is still on the mouse.
                return
        raise self.refused("The test window did not come to the front")

    async def close(self):
        """The end of its input closes it."""
        if self.process:
            process, self.process = self.process, None
            process.stdin.close()
            try:
                await asyncio.wait_for(process.wait(), 5)
            except TimeoutError:
                process.kill()
                await process.wait()
