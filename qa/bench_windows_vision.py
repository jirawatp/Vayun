"""Paced offline Windows checks for the pixel routines. Run under scripts/test_windows.py's job."""
import ctypes as c
import hashlib
import importlib
import importlib.util
import json
import os
from pathlib import Path
import random
import statistics
import sys
from time import perf_counter_ns, process_time_ns
from zipfile import ZipFile

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build/vision"
BASE = BUILD / "ref-7f232950.zip"
WARM = 31
sys.path.insert(0, str(ROOT))
from qa.bench_runtime_probe import stage_candidate
from qa.bench_local_visual import require


def stage(home):
    require(home.parent == BUILD and not home.exists(), "Choose a fresh staging folder")
    home.mkdir()
    stage_candidate(home)
    files = home / "openskydive_bridge"
    require(len(list(files.glob("*.py"))) == 98, "Unexpected Windows layout")
    for old in ("appearance", "color_block", "region_guard", "voice_overlap", "voice_ledger"):
        require(not (files / (old + ".py")).exists(), "Retired module staged")
    for name in ("pixels.py", "same_control.py", "vayun_vision.dll"):
        path = ROOT / "bridge/windows" / name if name.endswith(".py") else BUILD / "release" / name
        require((files / name).read_bytes() == path.read_bytes(), "Wrong staged image code")
    target = home / "reference/openskydive_bridge"
    target.mkdir(parents=True)
    with ZipFile(BASE) as archive:
        require(archive.comment == b"7f2329500681aa61104c88d803ecac4f47bcb840", "Wrong revision")
        for name in ("__init__", "appearance", "color_block", "pixels"):
            leaf = name + ".py"
            (target / leaf).write_bytes(archive.read("bridge/openskydive_bridge/" + leaf))
    print("Staged 98 modules and verified the vision DLL. Reference 7f232950.")


def package(path, name):
    directory = path / "openskydive_bridge"
    spec = importlib.util.spec_from_file_location(name, directory / "__init__.py",
                                                  submodule_search_locations=[str(directory)])
    pkg = importlib.util.module_from_spec(spec)
    sys.modules[name] = pkg
    spec.loader.exec_module(pkg)
    return importlib.import_module(name + ".pixels")


def reference(home):
    module = package(home / "reference", "_previous")
    blocks = importlib.import_module("_previous.color_block")
    appearance = importlib.import_module("_previous.appearance")
    module.look, module.compare_look = appearance.look, appearance.compare
    for name in ("agreed", "grow", "matches", "changed", "find", "only"):
        setattr(module, name, getattr(blocks, name))
    return module


def native(home):
    return package(home, "openskydive_bridge")


class Memory(c.Structure):
    _fields_ = [("length", c.c_uint32), ("faults", c.c_uint32)] + [
        (name, c.c_size_t) for name in ("peak_ws", "ws", "peak_paged", "paged", "peak_nonpaged",
                                       "nonpaged", "commit", "peak_commit", "private")
    ]


def memory():
    stats = Memory()
    stats.length = c.sizeof(stats)
    get = c.windll.kernel32.K32GetProcessMemoryInfo
    get.argtypes = (c.c_void_p, c.POINTER(Memory), c.c_uint32)
    require(get(-1, c.byref(stats), stats.length), "Windows memory counters")
    return {name: getattr(stats, name) for name in ("peak_ws", "ws", "peak_commit", "private")}


def board():
    a = Image.new("RGB", (640, 360), (15, 28, 32))
    a.paste((30, 187, 127), (90, 80, 128, 109))
    a.paste((240, 245, 251), (201, 91, 290, 119))
    for x in range(216, 270, 5):
        a.paste((35, 55, 63), (x, 100, x+3, 110))
    b = a.copy()
    b.paste((42, 72, 82), (90, 80, 128, 109))
    b.paste((30, 187, 127), (151, 161, 189, 190))
    return a, b


def sample(home, variant):
    a, b = board()
    area = (32, 22, 330, 241)
    lines = (("test", (216, 100, 270, 110)),)
    initial = memory()
    t = perf_counter_ns()
    module = (native if variant == "native" else reference)(home)
    ready = perf_counter_ns() - t
    durations = {name: [] for name in ("difference", "control", "blocks", "combined")}
    snapshots = {}
    start_cpu = process_time_ns()
    for index in range(1 + WARM):
        start = perf_counter_ns()
        delta = module.compare(a, b, (97, 81, 122, 106))
        after_diff = perf_counter_ns()
        known = module.look(a, (201, 91, 290, 119))
        look = module.compare_look(known, b)
        after_control = perf_counter_ns()
        first = module.agreed(a, 110, 97, area, lines)
        hit = module.matches(a, 110, 97, area, first, lines)
        moved = module.changed(b, first)
        distinct = module.only(b, area, first, lines)
        end = perf_counter_ns()
        require(delta.changed and delta.pixels == 625 and look.same and look.shape == look.tone == 0,
                "Incorrect change or appearance")
        require(hit == first and first.box == (90, 80, 128, 109) and moved and
                distinct.box == (151, 161, 189, 190), "Incorrect block")
        for key, ns in zip(durations, (after_diff-start, after_control-after_diff, end-after_control, end-start)):
            durations[key].append(ns)
        if index in (0, WARM):
            used = process_time_ns() - start_cpu
            snapshots["cold" if not index else "warm"] = {**memory(), "cpu_ns": used}
            start_cpu = process_time_ns()
    result = {"variant": variant, "import_ns": ready, "initial": initial, "samples": snapshots}
    for k, times in durations.items():
        result[k] = {"first_ns": times[0], "median_ns": statistics.median(times[1:]),
                     "p95_ns": sorted(times[1:])[29], "warm_ns": times[1:]}
    if variant == "native":
        dll = home / "openskydive_bridge/vayun_vision.dll"
        result["dll_sha256"] = hashlib.sha256(dll.read_bytes()).hexdigest()
    dest = home / (variant + ".json")
    with dest.open("x", encoding="utf-8") as output:
        json.dump(result, output, indent=2)
        output.write("\n")
    print(variant, "first ns", durations["combined"][0], "warm median ns", result["combined"]["median_ns"])


def inspect(value):
    if isinstance(value, str):
        return (value.code, str(value))
    if hasattr(value, "colour"):
        return (value.box, value.colour, round(value.spread, 7))
    if hasattr(value, "edges"):
        return (value.box, *(item if isinstance(item, bytes) else item.tobytes() for item in (value.edges, value.tone)))
    if hasattr(value, "__dataclass_fields__"):
        return vars(value)
    return value


def parity(home):
    old, new = reference(home), native(home)
    for name in ("appearance", "color_block"):
        require(importlib.util.find_spec("openskydive_bridge." + name) is None, "Checkout helper available")
    from unittest.mock import patch
    with patch.object(new, "__file__", str(home / "missing" / "pixels.py")):
        try:
            new.check_native()
        except new.Unreadable:
            pass
        else:
            raise AssertionError("A missing library must prevent checking")
    new.check_native()
    rng = random.Random(37)
    totals, errors = {}, []

    def check(op, *args):
        expected = getattr(old, op)(*args)
        result = getattr(new, op)(*args)
        if inspect(expected) != inspect(result):
            if op == "look" and expected and result:
                fields = []
                for part, left, right in zip(("box", "edges", "tone"), inspect(expected), inspect(result)):
                    if left != right:
                        delta = [(i, a, b) for i, (a, b) in enumerate(zip(left, right)) if a != b]
                        fields.append(f"{part} {len(delta)} diff {delta[:4]}")
                errors.append(f"look {expected.box} -> {result.box} {fields}")
            else:
                errors.append(f"{op} case {totals.get(op,0)}: {inspect(expected)} vs {inspect(result)}")
        totals[op] = totals.get(op, 0) + 1
        return expected, result

    for w in (4, 7, 10, 14, 17, 29, 45, 65, 90, 98, 100, 128):
        for h in (5, 13, 28):
            dims = (w+40, h+30)
            image = Image.frombytes("RGB", dims, rng.randbytes(3*dims[0]*dims[1]))
            box = (9, 8, w+9, h+8)
            before, after = check("look", image, box)
            check("look", image, box, (w+8, h+6))
            for shift in (0, 2, 3, 4):
                other = Image.new("RGB", dims, (50, 115, 229))
                other.paste(image, (shift, -shift))
                a, b = old.compare_look(before, other), new.compare_look(after, other)
                if inspect(a) != inspect(b):
                    errors.append(f"Control {w}x{h}, shift {shift}: {a} vs {b}")
                totals["compare_look"] = totals.get("compare_look", 0) + 1
                check("compare", image, other, box)
                check("compare", image, other)
    # Exercise the exact pass-order boundary on both sides for a 4x4
    # tone map and for the 6-pixel edge blocks on tall controls.
    for w, h in ((12, 20), (12, 21), (12, 24), (12, 25), (14, 25), (22, 45), (22, 46)):
        dims = (w + 10, h + 10)
        base = Image.frombytes("RGB", dims, rng.randbytes(3*dims[0]*dims[1]))
        other = Image.frombytes("RGB", dims, rng.randbytes(3*dims[0]*dims[1]))
        before, after = check("look", base, (9, 9, w+1, h+1))
        a, b = old.compare_look(before, other), new.compare_look(after, other)
        if inspect(a) != inspect(b):
            errors.append(f"Pass order {w}x{h}: {a} vs {b}")
        totals["compare_look"] += 1
    check("look", Image.new("RGB", (8, 7)), (2, 2, 4, 4), (100, 100))
    a, b = board()
    check("compare", a, b.crop((0, 0, 40, 50)))
    check("compare", a, b, (10, 10, 10, 15))
    area = (12, 12, 123, 92)
    start = Image.new("RGB", (145, 120), "black")
    start.paste((50, 100, 147), (30, 32, 56, 55))
    kept, _ = check("agreed", start, 35, 40, area, ())
    for n in range(90):
        img = Image.new("RGB", start.size, "black")
        x, y = (10 if n % 7 == 0 else 26), (84 if n % 11 == 0 else 33)
        w, h = (5, 22, 26, 27, 32)[n % 5], (19, 23, 25)[n % 3]
        rgb = (50, 100, (147, 177, 178, 148)[n % 4])
        img.paste(rgb, (x, y, x+w, y+h))
        if n % 6 == 1:
            img.paste((0, 0, 0), (x+1, y+5, x+4, y+9))
        if n % 8 == 2:
            img.paste(rgb, (75, 43, 101, 66))
        lines = (("ไทย", (x+1, y+1, x+5, y+5)),) if n % 9 == 2 else ()
        check("grow", img, x+4, y+3, area)
        check("agreed", img, x+4, y+3, area, lines)
        check("matches", img, x+4, y+3, area, kept, lines)
        check("changed", img, kept)
        check("find", img, area, kept, lines)
        check("only", img, area, kept, lines)
    for error in errors[:32]:
        print(error)
    print(json.dumps({"checked": totals, "total": sum(totals.values()), "mismatches": len(errors)}))
    require(not errors, "Windows parity failed")


def main():
    require(os.name == "nt" and sys.flags.isolated and sys.dont_write_bytecode, "Use Windows Python -I -B")
    verb, name = sys.argv[1:]
    require(name.isidentifier() and not (BUILD / name).is_symlink(), "Unknown folder")
    home = BUILD / name
    if verb in ("stage", "validate"):
        stage(home)
        if verb == "validate":
            parity(home)
    elif verb in ("reference", "native"):
        sample(home, verb)
    elif verb == "parity":
        parity(home)
    elif verb == "suite":
        import pytest
        module = native(home)
        module.check_native()
        tests = ["pixels", "appearance", "color_block", "pixel_check", "same_control", "watch_click", "watch_area"]
        # This one Linux test imports shell_ui, absent in the Windows
        # manifest. Run it in the complete checkout suite, unchanged.
        linux = "test_on_linux_the_desktops_own_ui_over_the_control_ends_it_without_the_hint_about_our_bar"
        code = pytest.main(["-q", "-p", "no:cacheprovider", "-k", "not " + linux] +
                           [str(ROOT / "bridge/tests" / f"test_{test}.py") for test in tests])
        for loaded in list(sys.modules):
            if loaded.startswith("openskydive_bridge."):
                file = getattr(sys.modules[loaded], "__file__", None)
                require(not file or Path(file).is_relative_to(home), "Checkout import in staging")
        raise SystemExit(code)
    else:
        raise ValueError("Unknown operation")


if __name__ == "__main__":
    main()
