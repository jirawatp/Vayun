"""Before and after Windows region and target checks. No capture, input or model."""
import hashlib
import importlib
import json
import os
from dataclasses import replace
from pathlib import Path
import random
import statistics
import sys
from time import perf_counter_ns, process_time_ns
from types import SimpleNamespace

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_windows_vision import BUILD, memory, package, require, stage

BASE = BUILD / "guardbase"
SHA = "9ac811a43a3676c6435fda776b587c83aef263c1e5d6c06ea9b3a9bb959b68bf"
WARM = 31


def digest(home):
    return hashlib.sha256((home / "openskydive_bridge/vayun_vision.dll").read_bytes()).hexdigest()


def load(home, reference=False):
    if reference:
        require(digest(home) == SHA, "Wrong preceding build")
    pkg = "_earlier" if reference else "openskydive_bridge"
    pixels = package(home, pkg)
    control = importlib.import_module(pkg + ".same_control")
    regions = importlib.import_module(pkg + ".region_guard") if reference else control
    return control, regions, pixels


def screens():
    first = Image.new("RGB", (640, 384), (230, 235, 241))
    first.paste((12, 75, 197), (200, 161, 296, 191))
    for x in range(212, 277, 5):
        first.paste("white", (x, 170, x+3, 184))
    overlay = first.copy()
    overlay.paste("black", (0, 0, 384, 352))
    return first, overlay


def found(label="Next", side="Item 24"):
    return {"source": [640, 384], "elements": [[label, 200, 161, 96, 30], [side, 110, 165, 41, 18],
                                              ["Vayun", 100, 68, 70, 10]]}


def sample(home, baseline):
    a, b = screens()
    frame = SimpleNamespace(width=704, height=422)
    area = (128, 96, 384, 320)
    stats = {"initial": memory()}
    start = perf_counter_ns()
    c, reg, _ = load(home, baseline)
    imported = perf_counter_ns() - start
    times = {k: [] for k in ("combined", "control", "area", "text")}
    cpu = process_time_ns()
    for turn in range(1 + WARM):
        t = perf_counter_ns()
        view = c.seen(frame, a, found())
        kept = c.control(view, 228, 172)
        measured = {}
        same = c.differs(kept, c.seen(frame, a, found(side="Item 25")), 230, 173, measured)
        change = c.differs(kept, c.seen(frame, a, found("Cancel")), 230, 173, {})
        t1 = perf_counter_ns()
        grid = reg.grid(a, view.content)
        blocked = reg.grid(b, view.content)
        outside = reg.outside(grid, blocked, area)
        inside = reg.over(grid, blocked, area)
        clean = reg.over(grid, grid, area)
        t2 = perf_counter_ns()
        lines = reg.placed_lines_in(view.lines, area)
        count = reg.new_text(lines, [("Item 26", (140, 165, 181, 183))])
        caution = reg.new_text(lines, [("Confirm", (214, 168, 266, 182))])
        end = perf_counter_ns()
        require(same is None and measured == {"overlap": 1, "window_share": 1, "shape": 0, "tone": 0}
                and change and "cancel" in change, "Control contract")
        require(outside and inside and clean is None and count is None and caution and "Confirm" in caution,
                "Area contract")
        for key, value in zip(times, (end-t, t1-t, t2-t1, end-t2)):
            times[key].append(value)
        if turn in (0, WARM):
            spent = process_time_ns() - cpu
            stats["warm" if turn else "cold"] = {**memory(), "cpu_ns": spent}
            cpu = process_time_ns()
    result = {"variant": "before" if baseline else "after", "dll_sha256": digest(home),
              "import_ns": imported, "samples": stats}
    for key, values in times.items():
        result[key] = {"first_ns": values[0], "warm_ns": values[1:],
                       "median_ns": statistics.median(values[1:]), "p95_ns": sorted(values[1:])[29]}
    with (home / "guards.json").open("x", encoding="utf-8") as fp:
        json.dump(result, fp, indent=2)
        fp.write("\n")
    print(result["variant"], "first ns", times["combined"][0], "warm median ns", result["combined"]["median_ns"])



def parity(home):
    old, oracle, _ = load(BASE, True)
    new, native, _ = load(home)
    new.check_native()
    counts = {}

    def check(kind, expected, actual):
        counts[kind] = counts.get(kind, 0) + 1
        require(expected == actual, f"{kind} {counts[kind]}: {expected!r} != {actual!r}")

    rng = random.Random(501)
    for size in [(1, 1), (16, 25), (32, 64), (32, 96), (32, 127), (33, 33), (319, 127),
                 (64, 480), (480, 64), (640, 384), (713, 457), (1280, 720)]:
        w, h = size
        a = Image.frombytes("RGB", size, rng.randbytes(w * h * 3))
        ref, candidate = oracle.grid(a, size), native.grid(a, size)
        check("grid", (ref.columns, ref.rows, bytes(map(int, ref.means))),
              (candidate.columns, candidate.rows, candidate.means))
        for box in [(0, 0, w, h), (w//3, h//3, 2*w//3+1, 2*h//3+1),
                    (0, 0, min(w, 63), min(h, 33)), (w//2, 0, w//2+1, h)]:
            for change in [None, box, (0, 0, w, h), (0, 0, w, min(32, h)), "resize"]:
                b = a.copy()
                if change == "resize":
                    b = Image.new("RGB", (w + 64, h + 32))
                elif change:
                    b.paste("black", change)
                other, current = oracle.grid(b, b.size), native.grid(b, b.size)
                check("differing", oracle.differing(ref, other), native.differing(candidate, current))
                check("outside", oracle.outside(ref, other, box), native.outside(candidate, current, box))
                check("over", oracle.over(ref, other, box), native.over(candidate, current, box))

    # Two independent covers can both exceed 30%. The old set can pick
    # either. Both must stop and the native warning names the leftmost one.
    def two_covers(mod):
        screen = Image.new("RGB", (320, 32))
        first = mod.grid(screen, screen.size)
        screen.paste("white", (0, 0, 128, 32))
        screen.paste("white", (160, 0, 320, 32))
        return mod.over(first, mod.grid(screen, screen.size), (0, 0, 320, 32))

    warnings = [f"something covering {n} of the area's 10 parts appeared over it" for n in (4, 5)]
    check("multiple", True, two_covers(oracle) in warnings)
    check("multiple", warnings[0], two_covers(native))

    pos = (10, 20, 110, 40)
    for first, last in [("Buy a life", "buy a lite"), ("BUY a life", "buy a life?"),
                        ("lif", "lit"), ("item 24", "Item 26"), ("① life", "① lite"),
                        ("๒๕๖๙", "๒๕๗๐"), ("ไทย  ๒", "ไทย 3"), ("a生命life", "a生命lite"),
                        ("no life²", "no lite²"), ("Life 8", "Lite 8"), ("ß 42", "SS 43"),
                        ("", "?"), ("", "||"), ("", "✓"), ("", "1 / 3"), ("", "٣٣"),
                        ("", "ทดสอบ" * 14), ("", "confirm"), ("OK", "ok"), ("", "")]:
        for x, y in [(0, 0), (50, 10), (50, 11), (51, 10), (200, 120)]:
            before = [(first, pos)]
            after = [("||", pos), (last, (10+x, 20+y, 110+x, 40+y)), ("123", pos)]
            check("text", oracle.new_text(before, after), native.new_text(before, after))
            check("placed", oracle.placed_lines_in(after, pos), native.placed_lines_in(after, pos))
    for system in ["win32", "darwin", "linux", "other"]:
        for scale in [1, 1.1, 1.25, 1.5, 2.0, 3.125]:
            for size in [(15, 12), (411, 375), (1541, 930)]:
                corner = old.buttons_corner(size, scale, system)
                check("corner", corner, new.buttons_corner(size, scale, system))
                for box in [pos, (0, 0, 10, 11), (1400, 1, 1410, 3), (25, 70, 225, 85)]:
                    check("touches", old.touches(box, corner), new.touches(box, corner))

    a, b = screens()
    frame = SimpleNamespace(width=704, height=422)

    def decide(module, origin, point, img, data, move, resize):
        start = module.seen(frame, a, origin, need_text=False)
        kept = module.control(start, *point)
        if isinstance(kept, str):
            return kept
        view = module.seen(frame, img, data, need_text=False)
        if resize:
            view = replace(view, frame=SimpleNamespace(width=720, height=422))
        scores = {}
        reason = module.differs(kept, view, *move, scores)
        return (kept.text, kept.box, kept.describe(), reason, scores)

    absent = {"elements": [], "source": [640, 384]}
    page = found()
    page["elements"].extend([[str(i) + chr(65+i), 50, i*10, 75, 8] for i in range(12)])
    for orig, point in [(found(), (228, 172)), (found(), (540, 218)), (absent, (100, 295)),
                        (found(), (1, 1)), (found("ยืนยัน"), (215, 173))]:
        cases = [orig, absent, page, found(), found("Cancel"), found(side="New row"),
                 found(side="Item ๔๒"), found("ถัดไป"), found("  nEXt ")]
        for shift in range(-30, 31, 3):
            changed = found()
            changed["elements"][0][1] += shift
            cases.append(changed)
        tests = [(a, data, point, False) for data in cases]
        tests += [(b, orig, point, False), (a, orig, point, True),
                  (a, orig, (500.5, 199), False), (a, orig, (230, 173.25), False)]
        for case in tests:
            check("control", decide(old, orig, point, *case), decide(new, orig, point, *case))
    for broken in [lambda: new.grid(a, (0, 1)), lambda: new.grid(a, (2000, 384)),
                   lambda: new.differing(new.Grid(2, 1, b"x"), new.Grid(2, 1, b"xy")),
                   lambda: new.new_text([], [("a", pos)] * 8193),
                   lambda: new.new_text([("x" * 65537, pos)], [])]:
        try:
            broken()
        except new.Unreadable:
            check("reject", True, True)
        else:
            raise AssertionError("Malformed observation accepted")
    print(json.dumps({"checks": counts, "total": sum(counts.values()), "sha256": digest(home)}))


def main():
    require(os.name == "nt" and sys.flags.isolated and sys.dont_write_bytecode, "Use Windows Python -I -B")
    op, name = sys.argv[1:]
    require(name.isidentifier() and not (BUILD / name).is_symlink(), "Fresh test folder name required")
    home = BUILD / name
    if op in ("before", "after"):
        require((home == BASE) == (op == "before"), "Wrong comparison folder")
        sample(home, home == BASE)
    elif op == "validate":
        require(not home.exists(), "Fresh directory required")
        stage(home)
        parity(home)
    else:
        raise ValueError("Unknown operation")


if __name__ == "__main__":
    main()
