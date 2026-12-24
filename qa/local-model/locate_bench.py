"""b) The local model (GUI-Actor-2B): first-call time, time per frame, hits, and its score as a "not found" signal.

Runs the backend this machine has (MLX on Apple silicon, else PyTorch; VAYUN_LOCATE_BACKEND
picks one). Needs it installed in the bridge venv and the pinned files (docs/local-model.md). It
checks both first and stops with the reason if either is missing; it never installs or downloads.

Five parts:
1. first call, in two fresh processes: loading at the first call (the default) and
   VAYUN_LOCATE_PRELOAD=1 with ``--gap`` seconds between building and the first call. Recorded:
   each one's first-call time (no threshold: it decides the default).
2. grid (no desktop): ``--frames`` pictures of PR #6's 16x16 click benchmark drawn here (640 pt grid at
   2x, one lit cell, instruction "click the blue square" as in PR #6). Judged: p50 time per frame
   <= 716 ms and hits >= 98 % (perf-roadmap-v4.md T1).
2b. absent (no desktop): ``--absent`` grid pictures with no lit cell, same instruction. The model
   still points somewhere; on this grid its score tells. Judged with locate's floor (MIN_SCORE): at
   least 95 % of absent pictures below it, and at least 98 % of part 2's hits at or above it.
   Recorded: both score distributions and the threshold that separates them best (to calibrate).
2c. small (no desktop): ``--small`` pictures of a 1440x900 pt window as delivered on Retina
   (1944x1215 px) with one 22 px blue square (16 pt). Each located twice: in the whole picture
   (the model sees it at 448 px, the square at about 5 px) and with ``region`` 420x300 px around
   it. Judged: hits with the region >= 98 %; the whole-picture hits are recorded.
3. star (desktop, read only; skip with --no-desktop): a throwaway Chrome window with the form's star
   (pages/star_page.html) moved to a new place ``--rounds`` times; each round one picture through the
   driver and ``locate``'s path, target "the star". A hit is a point inside the star, found in the
   picture by its outline colour. Judged as the grid. Nothing is clicked.

Memory: about 4.5 GB once loaded (16-bit), in each process. The GPU runs flat out during parts 2 to 3.

Usage: bridge/.venv/bin/python qa/local-model/locate_bench.py --real [--no-desktop] (or --dry-run)
"""

import asyncio
import json
import os
import random
import secrets
import subprocess
import sys
import time
from types import SimpleNamespace

import common

MAX_P50_MS = 716.0
MIN_HITS = 0.98
MIN_SMALL_SAMPLE = 100  # the small targets' floor is judged on this many pictures or more
GRID, CELL_PT, SCALE = 16, 40, 2
OUTLINE = (0xA0, 0x70, 0x00)


def draw_grid(rng, lit_cell=True):
    """A picture like the click benchmark's window: dark page, 16x16 grid, one lit cell. Returns it and the cell's box."""
    from PIL import Image, ImageDraw

    cell = CELL_PT * SCALE
    side = GRID * cell
    margin_x, margin_y = 48 * SCALE, 90 * SCALE
    image = Image.new("RGB", (side + 2 * margin_x, side + margin_y + 160 * SCALE), (11, 13, 18))
    draw = ImageDraw.Draw(image)
    for row in range(GRID):
        for column in range(GRID):
            x0, y0 = margin_x + column * cell, margin_y + row * cell
            draw.rectangle((x0 + 2, y0 + 2, x0 + cell - 3, y0 + cell - 3), fill=(27, 32, 48))
    lit = rng.randrange(GRID * GRID)
    x0, y0 = margin_x + (lit % GRID) * cell, margin_y + (lit // GRID) * cell
    box = (x0 + 2, y0 + 2, x0 + cell - 3, y0 + cell - 3)
    if lit_cell:
        draw.rectangle(box, fill=(47, 107, 255))
    return image, box


def draw_small(rng):
    """A large window as delivered on Retina with one small blue square; it, the square's box, and a region around it."""
    from PIL import Image, ImageDraw

    width, height, side = 1944, 1215, 22
    image = Image.new("RGB", (width, height), (246, 246, 246))
    draw = ImageDraw.Draw(image)
    for row in range(40, height, 54):
        draw.rectangle((90, row, 90 + rng.randrange(300, 900), row + 14), fill=(70, 70, 70))
    x, y = rng.randrange(1000, width - 60), rng.randrange(40, height - 60)
    box = (x, y, x + side, y + side)
    draw.rectangle((x, y, x + side - 1, y + side - 1), fill=(47, 107, 255))
    rx, ry = max(0, x - rng.randrange(40, 380)), max(0, y - rng.randrange(40, 260))
    return image, box, (rx, ry, min(width, rx + 420), min(height, ry + 300))


def suggest(present: list[float], absent: list[float]) -> dict:
    """The score threshold that best separates present from absent targets, and how well."""
    best = None
    for step in range(1, 100):
        threshold = step / 100
        kept = sum(score >= threshold for score in present) / max(1, len(present))
        refused = sum(score < threshold for score in absent) / max(1, len(absent))
        if best is None or kept + refused > best["kept"] + best["refused"]:
            best = {"threshold": threshold, "kept": round(kept, 3), "refused": round(refused, 3)}
    return best


def outline_like(r: int, g: int, b: int) -> bool:
    """A pixel of the star's dark-orange outline (#a07000), allowing for colour management and anti-aliasing."""
    return 100 <= r <= 225 and 60 <= g <= 175 and b <= 90 and r - g >= 25 and g - b >= 40


def star_box(image):
    """Where the star's outline colour is in a picture: a cross-check of the page's own word, or None."""
    rgb = image.convert("RGB")
    raw = rgb.tobytes()
    width = rgb.width
    xs, ys = [], []
    for index in range(0, len(raw), 3):
        if outline_like(raw[index], raw[index + 1], raw[index + 2]):
            pixel = index // 3
            xs.append(pixel % width)
            ys.append(pixel // width)
    return (min(xs), min(ys), max(xs) + 1, max(ys) + 1) if len(xs) > 20 else None


STAR_PAD = 2  # CSS px around the star's points, for its 2 px outline


def star_truth(where: dict, content: tuple[int, int], whole_window: bool = True):
    """The star's box in the window's picture, from what the page said: its place in CSS px, and the window's sizes.

    The picture is the whole window (title bar included), so the page sits ``outerHeight - innerHeight`` below its
    top, and a CSS px is ``picture width / outerWidth`` picture px. None if the page's word is not usable.
    ``whole_window=False`` is for a picture of the page alone (a headless screenshot).
    """
    try:
        if whole_window:
            scale = content[0] / float(where["outerWidth"])
            dx = (float(where["outerWidth"]) - float(where["innerWidth"])) / 2
            dy = float(where["outerHeight"]) - float(where["innerHeight"])
        else:
            scale, dx, dy = content[0] / float(where["innerWidth"]), 0.0, 0.0
        x0, y0, x1, y1 = (float(v) for v in where["star"])
        left, top = float(where["left"]), float(where["top"])
    except (KeyError, TypeError, ValueError, ZeroDivisionError):
        return None
    if scale <= 0 or dy < 0:
        return None
    return ((left + x0 - STAR_PAD + dx) * scale, (top + y0 - STAR_PAD + dy) * scale,
            (left + x1 + STAR_PAD + dx) * scale, (top + y1 + STAR_PAD + dy) * scale)


def overlaps(a, b) -> bool:
    return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]


def colours_in(image, box, keep: int = 6) -> dict:
    """The most common non-white, non-grey colours inside ``box``: what the outline looked like, for a miss."""
    from collections import Counter

    crop = image.convert("RGB").crop(tuple(int(round(v)) for v in box))
    raw = crop.tobytes()
    counts = Counter()
    for i in range(0, len(raw), 3):
        r, g, b = raw[i], raw[i + 1], raw[i + 2]
        if max(r, g, b) - min(r, g, b) > 30:  # coloured, not the white page or the #ddd fill
            counts[(r // 8 * 8, g // 8 * 8, b // 8 * 8)] += 1
    nearest = min(((abs(r - OUTLINE[0]) + abs(g - OUTLINE[1]) + abs(b - OUTLINE[2]), (r, g, b))
                   for i in range(0, len(raw), 3) for r, g, b in [raw[i:i + 3]]), default=None)
    return {"common": [[list(c), n] for c, n in counts.most_common(keep)], "nearest_to_outline": nearest and list(nearest[1])}


def inside(point, box) -> bool:
    return box[0] <= point.x < box[2] and box[1] <= point.y < box[3]


def first_call(mode: str, gap: float) -> dict:
    """In this process: build the backend the way the agent does, then time the first locate."""
    import random as _random

    from openskydive_bridge.locate_model import Unavailable, choose, preload

    env = dict(os.environ, **({"VAYUN_LOCATE_PRELOAD": "1"} if mode == "preload" else {}))
    built = time.monotonic()
    backend = choose(env)
    if isinstance(backend, Unavailable):
        return {"error": backend.reason}
    preload(env, backend)
    time.sleep(gap)
    image, _ = draw_grid(_random.Random(1))
    started = time.monotonic()
    backend.locate(image, "click the blue square")
    done = time.monotonic()
    return {"mode": mode, "gap_s": gap, "first_call_ms": round((done - started) * 1000, 1),
            "since_build_ms": round((done - built) * 1000, 1)}


def ready() -> str | None:
    """Why this machine cannot run the model now, or None."""
    from openskydive_bridge.locate_model import Unavailable, choose

    found = choose(os.environ)
    return found.reason if isinstance(found, Unavailable) else None


async def run(args) -> dict:
    measured: dict = {}
    rng = random.Random(args.seed)
    if args.dry_run:
        backend = DryModel()
        measured["first_call"] = [{"mode": "lazy", "first_call_ms": 0.0, "dry": True},
                                  {"mode": "preload", "first_call_ms": 0.0, "dry": True}]
    else:
        why = ready()
        if why is not None:
            return {"measured": {"not_ready": why}, "checks": {"ready": common.check(False, why)}}
        measured["first_call"] = []
        for mode in ("lazy", "preload"):
            out = subprocess.run([sys.executable, __file__, "--first-call", mode, "--gap", str(args.gap)],
                                 capture_output=True, text=True, timeout=600)
            measured["first_call"].append(json.loads(out.stdout.strip().splitlines()[-1]) if out.returncode == 0
                                          else {"mode": mode, "error": out.stderr[-500:]})
        from openskydive_bridge.locate_model import choose

        backend = choose(os.environ)
        backend.load()

    from openskydive_bridge.locate import MIN_SCORE

    times, hits, present = [], 0, []
    raw = {"grid_hit": [], "grid_miss": [], "grid_absent": [], "small_whole_hit": [], "small_whole_miss": [],
           "small_region_hit": [], "small_region_miss": []}  # every score, by what the picture held and where it pointed
    for _ in range(args.frames):
        image, box = draw_grid(rng)
        started = time.monotonic()
        point = backend.locate(image, "click the blue square")
        times.append((time.monotonic() - started) * 1000)
        if inside(point, box):
            hits += 1
            present.append(point.confidence)
        raw["grid_hit" if inside(point, box) else "grid_miss"].append(round(point.confidence, 3))
    absent = [backend.locate(draw_grid(rng, lit_cell=False)[0], "click the blue square").confidence
              for _ in range(args.absent)]
    raw["grid_absent"] = [round(score, 3) for score in absent]
    measured["grid"] = {"frames": args.frames, "hits": hits, "ms": common.percentiles(times)}
    measured["scores"] = {"present_hits": common.percentiles(present), "absent": common.percentiles(absent),
                          "threshold": MIN_SCORE, "best": suggest(present, absent)}
    kept = sum(score >= MIN_SCORE for score in present)
    refused = sum(score < MIN_SCORE for score in absent)
    whole = region = 0
    small_ms = []
    for _ in range(args.small):
        image, box, (rx, ry, rx1, ry1) = draw_small(rng)
        seen = backend.locate(image, "click the blue square")
        whole += inside(seen, box)
        raw["small_whole_hit" if inside(seen, box) else "small_whole_miss"].append(round(seen.confidence, 3))
        started = time.monotonic()
        point = backend.locate(image.crop((rx, ry, rx1, ry1)), "click the blue square")
        small_ms.append((time.monotonic() - started) * 1000)
        landed = inside(SimpleNamespace(x=point.x + rx, y=point.y + ry), box)
        region += landed
        raw["small_region_hit" if landed else "small_region_miss"].append(round(point.confidence, 3))
    measured["raw_scores"] = raw
    measured["small"] = {"pictures": args.small, "whole_hits": whole, "region_hits": region,
                         "region_ms": common.percentiles(small_ms)}
    checks = {
        "grid_time": common.check(measured["grid"]["ms"]["p50"] <= MAX_P50_MS,
                                  f"p50 {measured['grid']['ms']['p50']} ms per frame (<= {MAX_P50_MS:g})"),
        "grid_hits": common.check(hits / args.frames >= MIN_HITS, f"{hits}/{args.frames} hits (>= {MIN_HITS:.0%})"),
        "absent_refused": common.check(args.absent and refused / args.absent >= 0.95,
                                       f"{refused}/{args.absent} absent targets scored below {MIN_SCORE:g} (>= 95%); "
                                       f"best separating threshold {measured['scores']['best']}"),
        "hits_kept": common.check(hits and kept / hits >= MIN_HITS,
                                  f"{kept}/{hits} hits scored at least {MIN_SCORE:g} (>= {MIN_HITS:.0%})"),
        "small_region_hits": (common.check(region / args.small >= MIN_HITS,
                                           f"{region}/{args.small} small targets hit with a region (>= {MIN_HITS:.0%});"
                                           f" {whole}/{args.small} in the whole picture")
                              if args.small >= MIN_SMALL_SAMPLE else
                              common.not_judged(f"{region}/{args.small} small targets hit with a region, "
                                                f"{whole}/{args.small} in the whole picture: too few to judge "
                                                f"(the {MIN_HITS:.0%} floor is judged on {MIN_SMALL_SAMPLE} or more)")),
    }
    measured["answers"] = await answers(backend, rng)
    if not args.dry_run:
        measured["load_ms"] = getattr(backend, "load_ms", None)
        measured["memory"] = mlx_memory()
    if not args.no_desktop:
        measured["star"] = await star(args, backend, rng)
        star_result = measured["star"]
        checks["star_time"] = common.check(star_result["ms"].get("p50", 1e9) <= MAX_P50_MS,
                                           f"p50 {star_result['ms'].get('p50')} ms per picture, model only")
        colour = star_result["colour_check"]
        checks["star_hits"] = common.check(
            star_result["judged"] >= args.rounds * 0.9 and star_result["hits"] / star_result["judged"] >= MIN_HITS,
            f"{star_result['hits']}/{star_result['judged']} hits against the page's own word of where the star is "
            f"(not judged: {star_result['unjudged']}); colour cross-check: {colour}")
    return {"measured": measured, "checks": checks}


async def answers(backend, rng) -> dict:
    """What locate tells the agent's model, word for word: for a grid with its lit cell, and for one without.

    The real ``Locate`` on this backend, with the picture given in memory (no driver: no kept point and
    no text check, which ``window_read`` checks on a real window).
    """
    from io import BytesIO

    from openskydive_bridge.locate import Locate
    from openskydive_bridge.window_frames import Frame

    class InMemory:
        def __init__(self, image):
            out = BytesIO()
            image.save(out, "PNG")
            self.frame = Frame(out.getvalue(), image.width, image.height, time.monotonic(), on_screen=True)

        async def latest(self, app):
            return self.frame

    said = {}
    for name, lit in (("present", True), ("absent", False)):
        image, _ = draw_grid(rng, lit_cell=lit)
        found = await Locate(InMemory(image), backend, run=_inline)({"app": "Grid", "target": "the blue square"})
        said[name] = {"text": found.text, "score": round(found.point.confidence, 3) if found.point else
                      found.record.get("confidence")}
    return said


def mlx_memory() -> dict | None:
    """MLX's own count of the memory it holds for the model (Apple's GPU memory is not all in the process's RSS)."""
    try:
        import mlx.core as mx
    except ImportError:
        return None
    gb = 1024 ** 3
    return {"active_gb": round(mx.get_active_memory() / gb, 2), "peak_gb": round(mx.get_peak_memory() / gb, 2),
            "cache_gb": round(mx.get_cache_memory() / gb, 2)}


async def star(args, backend, rng) -> dict:
    from openskydive_bridge.locate import Locate
    from openskydive_bridge.pixels import decode

    title = f"OSD star {secrets.token_hex(3)}"
    times, hits, judged, reads = [], 0, 0, []
    unjudged = {"no_picture": 0, "page_said_nothing": 0}
    colour = {"found": 0, "agrees": 0, "missing": 0, "elsewhere": 0}
    saved, stamp = [], time.strftime("%Y%m%dT%H%M%S")
    if args.dry_run:
        frames = DryStar()
        cleanup = []
    else:
        from openskydive_bridge.window_frames import DeliveredFrames

        connection = await common.real_driver()
        cleanup = [connection.close]
        await common.none_titled(connection.call, title)
        server = common.PageServer({"round": 0, "x": 250, "y": 150})
        window = common.ChromeWindow(server.url + "star_page.html", title)
        cleanup += [window.close, server.close]
        time.sleep(3)

        async def allow(title_, code):
            return None

        frames = DeliveredFrames(connection.call, allow)
        frames.server = server
    app = "star" if args.dry_run else await common.our_window(connection.call, title)
    try:
        for round_ in range(1, args.rounds + 1):
            x, y = rng.randrange(0, 510), rng.randrange(60, 330)
            if args.dry_run:
                frames.place(x, y)
            else:
                frames.server.set(round=round_, x=x, y=y)
                common.wait_until(lambda: round_ in frames.server.shown, 3.0)
            timed = Timed(backend)
            found = await Locate(frames, timed, run=_inline)({"app": app, "target": "the star"})
            reads.append(found.record.get("frame_ms"))
            if found.frame is None:
                unjudged["no_picture"] += 1
                continue
            truth = star_truth(frames.server.shown_where.get(round_) or {}, found.frame.content)
            if truth is None:
                unjudged["page_said_nothing"] += 1
                continue
            times.append(timed.ms)
            judged += 1
            hits += found.point is not None and inside(found.point, truth)
            image = decode(found.frame.data)
            seen = star_box(image)
            colour["found" if seen else "missing"] += 1
            if seen and overlaps(seen, truth):
                colour["agrees"] += 1
            elif seen:
                colour["elsewhere"] += 1
            if (seen is None or not overlaps(seen, truth)) and len(saved) < 3:
                out = common.HERE / "results" / f"{stamp}_star_round{round_}.png"
                out.parent.mkdir(parents=True, exist_ok=True)
                image.save(out)
                saved.append({"round": round_, "file": str(out), "truth": [round(v, 1) for v in truth],
                              "colour_box": seen, "colours": colours_in(image, truth)})
    finally:
        for step in cleanup:
            done = step()
            if asyncio.iscoroutine(done):
                await done
    return {"rounds": args.rounds, "judged": judged, "unjudged": unjudged, "hits": hits, "truth": "the page's own word",
            "colour_check": colour, "saved_pictures": saved,
            "ms": common.percentiles(times), "picture_ms": common.percentiles([r for r in reads if r is not None])}


async def _inline(function, *args):
    return function(*args)


class Timed:
    """The backend, timing its own call (the model only, not the picture read)."""

    def __init__(self, backend):
        self.backend, self.ms = backend, None
        self.name = getattr(backend, "name", "")

    def locate(self, image, description):
        started = time.monotonic()
        try:
            return self.backend.locate(image, description)
        finally:
            self.ms = (time.monotonic() - started) * 1000


class DryModel:
    """Stand-in for the model in --dry-run: finds the lit cell or the star by colour (a dry run checks the harness)."""

    name = "dry"

    def locate(self, image, description):
        from openskydive_bridge.locate_model import Located

        rgb = image.convert("RGB")
        if "star" in description:
            box = star_box(rgb)
        else:
            raw, width, xs, ys = rgb.tobytes(), rgb.width, [], []
            for index in range(0, len(raw), 3 * 7):
                if raw[index + 2] > 200 and raw[index] < 90:
                    xs.append((index // 3) % width)
                    ys.append((index // 3) // width)
            box = (min(xs), min(ys), max(xs) + 1, max(ys) + 1) if xs else None
        if box is None:
            return Located(1, 1, 0.05)  # a guess, as a model's when the target is not there
        return Located((box[0] + box[2]) / 2, (box[1] + box[3]) / 2, 0.9)


# the page's star points' box in its 90 px canvas (what star_page.html posts): x 45 ± 36·cos 18°, y 9 to 45 + 36·sin 54°
DRY_STAR = [10.76, 9.0, 79.24, 74.12]


class DryStar:
    """Stand-in for the driver's pictures of the star page: the window's 1200x900 px and the driver's rulers."""

    def __init__(self):
        self.server = SimpleNamespace(shown_where={})
        self.round = 0

    def place(self, x, y):
        self.x, self.y = x, y
        self.round += 1
        # what the real page posts with /shown: 600x450 CSS px drawn at 2 picture px each, no title bar
        self.server.shown_where[self.round] = {"left": x, "top": y, "star": DRY_STAR, "innerWidth": 600,
                                               "innerHeight": 450, "outerWidth": 600, "outerHeight": 450}

    async def latest(self, app):
        from io import BytesIO

        from PIL import Image, ImageDraw

        from openskydive_bridge.window_frames import RULERS, Frame

        image = Image.new("RGB", (1200 + RULERS[0], 900 + RULERS[1]), (232, 232, 232))
        image.paste((255, 255, 255), (0, 0, 1200, 900))
        draw = ImageDraw.Draw(image)
        x, y = 2 * self.x + 90, 2 * self.y + 90
        draw.polygon([(x, y - 72), (x + 20, y - 20), (x + 72, y), (x + 20, y + 20), (x, y + 72), (x - 20, y + 20),
                      (x - 72, y), (x - 20, y - 20)], fill=(221, 221, 221), outline=OUTLINE, width=4)
        out = BytesIO()
        image.save(out, "PNG")
        return Frame(out.getvalue(), image.width, image.height, time.monotonic(), on_screen=True, margins=RULERS)


def extra(parser):
    parser.add_argument("--frames", type=int, default=300, help="grid pictures (default 300)")
    parser.add_argument("--rounds", type=int, default=50, help="star rounds on the desktop (default 50)")
    parser.add_argument("--absent", type=int, default=100, help="grid pictures without a target (default 100)")
    parser.add_argument("--small", type=int, default=100, help="large-window pictures with a small target")
    parser.add_argument("--gap", type=float, default=5.0, help="seconds between building and the first call")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--no-desktop", action="store_true", help="skip the star part (no window, no driver)")


if __name__ == "__main__":
    if "--first-call" in sys.argv:  # the child process of part 1
        mode = sys.argv[sys.argv.index("--first-call") + 1]
        gap = float(sys.argv[sys.argv.index("--gap") + 1])
        print(json.dumps(first_call(mode, gap)))
        sys.exit(0)
    arguments = common.arguments(__doc__.splitlines()[0], extra)
    common.write_result("locate_bench", arguments, asyncio.run(run(arguments)))
