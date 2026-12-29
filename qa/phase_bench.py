"""Compare two Windows builds of one migration phase: plan, run on a real PC, then compare.

  plan                                       what would run and for how long. Touches nothing.
  run --build NAME=FOLDER --build NAME=FOLDER --out FOLDER
                                             reference first, then the end build. Writes NAME.json for each.
  run --itself --build NAME=FOLDER --out FOLDER
                                             one build in both places, to see how far the same program measures apart.
  look --seconds 60                          the counters of a Vayun you opened yourself. Starts, changes and ends nothing.
  compare REFERENCE.json END.json            a verdict for every metric of every workload.
  summary REFERENCE.json END.json [REFERENCE.json END.json]
                                             the same for a reader: what was measured, before, after, better or not.
                                             The second pair is from run --without-cpu-cap and adds its times.

Both builds are unpacked folders. Nothing is installed, and no key, model, personal window or real input is used.
Steps for a PC: qa/windows-runtime/phase-bench.md. How to read the result: docs/performance.md.
"""

import argparse
import asyncio
import hashlib
from importlib.util import find_spec
from itertools import pairwise
import json
from pathlib import Path
import secrets
from statistics import median
import sys
import tempfile
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "qa"))
import bench_window
import phase_rules as rules

BLOCKS = 5
# The slowest launches of a computer come right after another one: scanners and caches are still busy with it.
GAP_S = 31
RUN_LIMIT_S = 600
NOTABLE = 0.05  # Two runs of one program that differ by less are not worth a line.
LARGEST = 200  # Files a report names with their size. The rest is one sum.
WATCH_S = 5  # As often as the other Windows test runners look at the memory of the computer.
# Everything that decides what is measured. Two reports with another version of any of these are not comparable.
KIT = ("qa/phase_bench.py", "qa/phase_rules.py", "qa/phase_workloads.py", "qa/phase_windows.py", "qa/bench_mcp_batch.py",
       "qa/bench_mcp_decision.py", "qa/bench_mcp_drive.py", "qa/bench_mcp_handoff.py", "qa/bench_native_agent.py",
       "qa/bench_remote_demo.py", "qa/profile_mcp_calls.py", "qa/profile_mcp_session.py", "scripts/test_windows.py",
       "qa/phase_page.py", "qa/bench_window.py", "qa/bench-window/main.rs", "qa/bench-window/Cargo.toml",
       "qa/bench-window/Cargo.lock", "bridge/tests/__init__.py", "bridge/tests/fake_app.py", "bridge/tests/test_driving.py",
       "bridge/tests/test_window_frames.py")
# The scripted app of `mcp-decision` comes from the bridge's tests, and through them from most of the bridge.
KIT_FOLDERS = ("bridge/openskydive_bridge", "bridge/tests/mcp_reference")


class Build(NamedTuple):
    label: str
    folder: Path
    exe: Path
    python: Path | None
    identity: dict
    sizes: dict = {}  # The bytes of every file, by its path in the folder.


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def open_build(text):
    """NAME=FOLDER of an unpacked build. Reads it once in full: its size is a metric and its digest its identity."""
    label, _, folder = text.partition("=")
    if not rules.LABEL.fullmatch(label) or not folder:
        raise SystemExit("Give a build as NAME=FOLDER. The name takes small letters, digits, dots and dashes")
    try:
        folder = Path(folder).resolve(strict=True)
        exe = folder / "vayun.exe"
        if not exe.is_file():
            raise SystemExit(f"{label}: no vayun.exe in this folder")
        # An installed copy is somebody's, and a cargo folder has gigabytes no installation has. Since 1.101 cargo makes
        # neither deps nor .fingerprint there.
        if any((folder / name).exists() for name in ("uninstall.exe", "Uninstall.exe", "deps", ".fingerprint", ".cargo-lock")):
            raise SystemExit(f"{label}: give an unpacked copy, not an installation or a cargo target folder")
        paths = sorted(folder.rglob("*"))
        if any(path.is_symlink() or path.is_junction() for path in paths):
            raise SystemExit(f"{label}: the folder has links, so its size is not its own")
        files = [path for path in paths if path.is_file()]
        whole, sizes = hashlib.sha256(), {}
        for path in files:
            name = path.relative_to(folder).as_posix()
            whole.update(f"{name}\n{digest(path)}\n".encode())
            sizes[name] = path.stat().st_size
    except OSError as error:
        raise SystemExit(f"{label}: the build cannot be read ({type(error).__name__})") from None
    python = folder / "bridge/runtime/python.exe"
    python = python if python.is_file() else None
    identity = dict(exe_sha256=digest(exe), exe_bytes=exe.stat().st_size, files=len(files), bytes=sum(sizes.values()),
                    digest=whole.hexdigest(), python=python is not None)
    return Build(label, folder, exe, python, identity, sizes)


def kit_files():
    found = (path.relative_to(ROOT).as_posix() for folder in KIT_FOLDERS for path in (ROOT / folder).rglob("*")
             if path.suffix in (".py", ".json"))
    return sorted({*KIT, *found})


def protocol(uncapped=False):
    kit = hashlib.sha256()
    for name in kit_files():
        text = (ROOT / name).read_bytes().replace(b"\r\n", b"\n")
        kit.update(f"{name}\n{hashlib.sha256(text).hexdigest()}\n".encode())
    return dict(kit=kit.hexdigest(), untimed_starts=1, gap_s=GAP_S, cpu_percent=100 if uncapped else 10,
                memory_mib=1920)


def minutes(names, blocks):
    """The work of a run lasts longer than one gap, so its warm start waits for nothing. Every other start does.

    An untimed run has no warm start, and what it does after its last start fits into the gap.
    """
    return sum((max(1, work.launches - 1) * GAP_S + work.seconds) * blocks * len(rules.ORDER)
               + (work.launches - ("start_warm_ms" in work.metrics)) * GAP_S * len(rules.UNTIMED)
               for work in map(rules.WORKLOADS.get, names)) / 60


def plan(names, blocks, uncapped=False):
    print("Before the first block of a workload each build is started once, the end build first. "
          "These times are not used. A failure counts.")
    print(f"{blocks} blocks per workload. A block is four runs: reference, end, end, reference.")
    print("Each run: cold start, idle, paced work, the same work back to back, cancel, stop, reconnect, close, warm start.")
    print(f"At least {GAP_S} s between two program starts. CPU {'without a cap' if uncapped else '10%'}, "
          "memory 1,920 MiB for everything together.\n")
    for name in names:
        work = rules.WORKLOADS[name]
        note = f" Only if both builds know {work.needs}." if work.needs else ""
        metrics = f"{len(work.metrics):>2} metric{'s' if len(work.metrics) != 1 else ' '}"
        print(f"{name:<13} about {minutes([name], blocks):4.0f} min  {metrics}  {work.about}.{note}")
    print(f"\nTogether about {minutes(names, blocks) / 60:.1f} hours. "
          "Workloads can be run on different evenings with --only and the same --out.")
    print("\nNot covered, so still open after a clean result:")
    for text in rules.UNCOVERED:
        print(" -", text)


def cause(error):
    while isinstance(error, BaseExceptionGroup):
        error = error.exceptions[0]
    return type(error).__name__


def package(sizes, private):
    """The largest files of a build, and the rest as one sum. A slash cannot stand in a report, so " > " does."""
    largest = sorted(sizes, key=lambda name: (-sizes[name], name))[:LARGEST]
    listed = []
    for n, name in enumerate(largest, 1):
        shown = rules.UNSAFE.sub("_", name.replace("/", " > "))[-110:]
        listed.append([f"file {n}" if rules.names_someone(shown, private) else shown, sizes[name]])
    return dict(largest=listed, others=[len(sizes) - len(largest), sum(sizes.values()) - sum(size for _, size in listed)])


def fresh(build, role, machine, private=(), itself=False, uncapped=False):
    return dict(format=rules.FORMAT, kit=rules.KIT_NAME, role=role, label=build.label, identity=build.identity,
                itself=itself, protocol=protocol(uncapped), machine=machine, workloads={}, no_counterpart={}, interrupted=[],
                package=package(build.sizes, private))


def load(path):
    if path.stat().st_size > 2**26:
        raise ValueError
    return json.loads(path.read_text(encoding="utf8"))


def save(out, reports, private):
    for report in reports:
        rules.check_private(report, private)
    for report in reports:
        pending = out / f"{report['label']}.json.new"
        pending.write_text(json.dumps(report, indent=1) + "\n", encoding="utf8")
        pending.replace(out / f"{report['label']}.json")


def prepare(out, builds, names, machine, private=(), itself=False, uncapped=False):
    """New reports, or the earlier ones of the same builds, kit and computer, to add workloads to."""
    reports = [fresh(build, role, machine, private, itself, uncapped) for build, role in zip(builds, ("reference", "end"))]
    for n, report in enumerate(reports):
        path = out / f"{report['label']}.json"
        if not path.exists():
            continue
        try:
            earlier = load(path)
            same = all(earlier[key] == report[key]
                       for key in ("format", "kit", "role", "itself", "identity", "protocol", "machine"))
        except (ValueError, KeyError, TypeError, OSError):
            same = False
        if not same:
            raise SystemExit(f"{report['label']}.json is from another build, kit or computer. Choose a new folder")
        if repeated := [name for name in names if name in earlier["workloads"]]:
            raise SystemExit(f"Already measured: {', '.join(repeated)}. Choose a new folder to measure again")
        reports[n] = earlier
    if len(reports) == 2 and set(reports[0]["workloads"]) != set(reports[1]["workloads"]):
        raise SystemExit("The two earlier reports do not belong together. Choose a new folder")
    return reports


async def session(builds, names, blocks, host, pacer, out, reports, kinds, measure):
    """All runs of the chosen workloads, one after another. Every failed run is kept as a failed run."""
    private = host.private()
    for name in names:
        if rules.WORKLOADS[name].needs and any(build.python for build in builds):
            print(f"{name}: skipped. {rules.NO_COMMAND}")
            for report in reports:
                report["no_counterpart"][name] = rules.NO_COMMAND
            save(out, reports, private)
            continue
        identifier, untimed, runs = secrets.token_hex(16), [[] for _ in builds], [[] for _ in builds]
        done = 0
        first, order = ([side for side in sides if side < len(builds)] for sides in (rules.UNTIMED, rules.ORDER))
        try:
            for side in first:
                untimed[side].append(await one(kinds[name], builds[side], host, pacer, measure, untimed=True))
                print(f"{name} before the first block, {builds[side].label}, times not used: {ended(untimed[side][0])}",
                      flush=True)
            for block in range(blocks):
                for slot, side in enumerate(order):
                    run = await one(kinds[name], builds[side], host, pacer, measure)
                    runs[side].append(dict(block=block, slot=slot, **run))
                    print(f"{name} block {block + 1} of {blocks}, run {slot + 1} of {len(order)}, {builds[side].label}: "
                          f"{ended(run)}", flush=True)
                done += 1
                if block == 0 and any(not any(run["ok"] for run in part) for part in runs):
                    print(f"{name}: a build failed every run of the first block. Going on would only repeat that")
                    break
        except BaseException:
            for report, start, part in zip(reports, untimed, runs):
                failed = sum(not run["ok"] for run in start + part)
                report["interrupted"].append(dict(workload=name, runs=len(part), failed=failed))
            save(out, reports, private)
            raise
        for report, start, part in zip(reports, untimed, runs):
            report["workloads"][name] = dict(session=identifier, blocks=done, untimed=start, runs=part)
        save(out, reports, private)


def ended(run):
    return "ok" if run["ok"] else f"FAILED at {run['stage']} ({run['error']})"


async def opened(host, names, work):
    """The work, with the test window open around it when a workload looks at it."""
    try:
        if "window" in names:
            await host.window.front()  # It may need one click of the person, who is still here now.
        await work
    finally:
        work.close()
        await host.window.close()


async def watched(work, headroom):
    """The work, ended when it takes too long or when the computer runs short of memory while it goes on."""
    task = asyncio.ensure_future(work)
    try:
        async with asyncio.timeout(RUN_LIMIT_S):
            while not (await asyncio.wait({task}, timeout=WATCH_S))[0]:
                headroom()
        return task.result()
    finally:
        task.cancel()
        await asyncio.wait({task})  # It still has to end what it started.


async def one(kind, build, host, pacer, measure, untimed=False):
    where = ["start"]
    folder = ROOT / "build"
    folder.mkdir(exist_ok=True)
    # A browser of the app can hold a file of its profile for a moment longer than the app lives.
    with tempfile.TemporaryDirectory(prefix="vayun-phase-", dir=folder, ignore_cleanup_errors=True) as home:
        try:
            metrics = await watched(measure(kind, build, Path(home), host, pacer, stage=where.append, untimed=untimed),
                                    host.headroom)
            return dict(ok=True, metrics=metrics)
        except host.refused:  # The computer is out of room. That says nothing about the build.
            raise
        except Exception as error:
            # Only the type: a message can hold a path or what a program printed.
            return dict(ok=False, stage=where[-1], error=cause(error), metrics={})


def run(args, names):
    if not __debug__:
        raise SystemExit("Run without -O: the scripted app checks every message with an assertion")
    if args.itself and len(args.build) != 1:
        raise SystemExit("Give one build with --itself. It takes both places")
    if not 1 <= len(args.build) <= 2:
        raise SystemExit("Give the reference build first and then the end build. One build alone is only a trial")
    if not (find_spec("mcp") and find_spec("PIL")):
        # Found out later, this would look like a build that fails.
        raise SystemExit("Install mcp and pillow for this Python first (qa/windows-runtime/phase-bench.md, step 1)")
    if not args.out.parent.is_dir():
        raise SystemExit("The folder above --out does not exist")
    builds = [open_build(text) for text in args.build]
    if len({build.label for build in builds}) != len(builds) or len({b.identity["digest"] for b in builds}) != len(builds):
        raise SystemExit("Give two different builds with two different names. For one build in both places use --itself")
    if args.itself:
        builds.append(builds[0]._replace(label=f"{builds[0].label[:26]}-again"))
    from phase_windows import Host

    host = Host(100) if args.without_cpu_cap else Host()
    from phase_workloads import KINDS, measure
    from profile_mcp_calls import Pacer

    if "window" in names and not bench_window.EXE.is_file():
        raise SystemExit(f"Build the test window first: {bench_window.BUILD}")
    args.out.mkdir(exist_ok=True)
    reports = prepare(args.out, builds, names, host.machine(), host.private(), args.itself,
                      args.without_cpu_cap)
    try:
        rules.check_private(reports, host.private())  # Found out later, this would cost the measurement.
    except ValueError:
        raise SystemExit("Name the builds without the name of this user or computer") from None
    plan(names, args.blocks, args.without_cpu_cap)
    print("\nLeave the computer alone until the end. Ctrl+C stops, and only what the kit started ends.\n", flush=True)
    try:
        asyncio.run(opened(host, names, session(builds, names, args.blocks, host, Gap(Pacer()), args.out, reports, KINDS,
                                                measure)))
    except KeyboardInterrupt:
        raise SystemExit("Stopped. Finished workloads are saved, the open one has to be run again") from None
    except host.refused as error:
        raise SystemExit(f"Stopped: {error}. Finished workloads are saved, the open one has to be run again") from None
    print("Done. Next: compare with the reference report first, then the end report.")
    return 0


def seen(readings):
    """What a person writes down about a Vayun that was watched for a while: the usual value, and the most."""
    def added(name):  # A process that ends takes its counters along. That is no work undone.
        return sum(max(0, after[name] - before[name]) for before, after in pairwise(readings))

    spent = readings[-1]["at"] - readings[0]["at"]
    rows = [("CPU", "% of one core", added("cpu_ms") / spent / 10, None)]
    for name, title, unit in (("gpu_percent", "GPU", "%"), ("private", "Private memory", "bytes"),
                              ("ws", "Working set", "bytes"), ("gpu_memory", "GPU memory", "bytes"),
                              ("handles", "Handles", "handles"), ("threads", "Threads", "threads"),
                              ("processes", "Processes", "processes"),
                              ("net_connections", "Connections inside this computer", "connections"),
                              ("net_remote", "Connections past this computer", "connections")):
        # The first GPU value covers no time yet.
        values = [reading[name] for reading in readings[name == "gpu_percent":]]
        rows.append((title, unit, *((None, None) if None in values else (median(values), max(values)))))
    for name, title in (("read_bytes", "Read, files and pipes"), ("write_bytes", "Written, files and pipes")):
        rows.append((title, "bytes", added(name), None))
    return rows


def look(args):
    from phase_windows import look

    print(f"Looking for {args.seconds} s. Nothing is started, changed or ended.\n", flush=True)
    readings = look(args.seconds)
    if len(readings) < 2 or readings[-1]["processes"] == 0:
        raise SystemExit("Vayun was closed meanwhile")
    print("| Over this time | Usual, or in total | Most |\n| --- | ---: | ---: |")
    for title, unit, usual, most in seen(readings):
        print(f"| {title} | {readable(usual, unit)} | {readable(most, unit)} |")
    return 0


class Gap:
    """The pacer of qa/profile_mcp_calls.py, with a second to spare, and also after a start that failed."""

    def __init__(self, pacer):
        self.pacer = pacer

    async def wait(self):
        await self.pacer.wait()
        await asyncio.sleep(GAP_S - 30 if self.pacer.ready else 0)
        self.pacer.started()

    def started(self):
        self.pacer.started()


def shown(value):
    if value is None:
        return "-"
    return f"{value:,.0f}" if abs(value) >= 1000 or value == int(value) else f"{value:,.3f}"


def report_result(result, every):
    rows = result["rows"]
    print(f"{'workload':<13} {'metric':<20} {'':<7} {'reference':>14} {'end':>14}  {'end minus reference':<32} verdict")
    for item in rows:
        if every or item["verdict"] != rules.PASS:
            found = "" if item["interval"] is None else " to ".join(map(shown, item["interval"]))
            print(f"{item['workload']:<13} {item['metric']:<20} {item['statistic']:<7} {shown(item['reference']):>14} "
                  f"{shown(item['end']):>14}  {found:<32} {item['verdict']}{' (' + item['note'] + ')' if item['note'] else ''}")
    counts = {}
    for item in rows:
        counts[item["verdict"]] = counts.get(item["verdict"], 0) + 1
    print("\n" + ", ".join(f"{count} {verdict}" for verdict, count in counts.items()))
    report_open(result)


def report_noise(result, every):
    rows = rules.noise(result)
    print("One build in both places. Any difference is the computer, not a build. A gain below the last column cannot be "
          "shown on it.\n")
    print(f"{'workload':<13} {'metric':<20} {'':<7} {'usual value':>14} {'measured apart':>16} {'of the value':>13}")
    for item in rows:
        share = item["off"] / abs(item["value"]) if item["value"] else None
        if every or item["apart"] or share is None or share > NOTABLE:
            print(f"{item['workload']:<13} {item['metric']:<20} {item['statistic']:<7} {shown(item['value']):>14} "
                  f"{shown(item['off']):>16} {'-' if share is None else format(share, '.1%'):>13}"
                  f"{'  a false difference' if item['apart'] else ''}")
    apart = sum(item["apart"] for item in rows)
    print(f"\n{len(rows)} rows. {apart} show a difference that is not there. Up to one row in twenty does that by chance."
          f"{'' if every else f' Rows below {NOTABLE:.0%} are left out.'}")
    if missing := [item for item in result["rows"] if item["verdict"] == rules.MISSING]:
        print(f"{len(missing)} rows have no value: "
              + ", ".join(sorted({f"{item['workload']} {item['metric']}" for item in missing})[:12]))
    if failed := [item for item in result["rows"] if item["metric"] in rules.TOPICS["Must stay at zero"] and item["end"]]:
        print("Failed runs, processes left behind or outside connections in: "
              + ", ".join(sorted({item["workload"] for item in failed})))
    print("This is no verdict about any build.")


def report_open(result):
    """What the numbers above leave open, and the verdict. It ends every kind of output."""
    for name, why in result["no_counterpart"].items():
        print(f"No counterpart, so not compared: {name}. {why}.")
    for item in result["interrupted"]:
        print(f"Stopped by hand or for lack of room: {item['workload']} after {item['runs']} runs. Only their failures "
              f"count: {item['failed'][0]} of the reference, {item['failed'][1]} of the end build.")
    print("\nNo evidence from this kit, whatever the result above:")
    for text in result["uncovered"]:
        print(" -", text)
    print({rules.PASS: "\nEvery measured metric passed. This is not a permission to install or release.",
           rules.FAIL: "\nFAIL: at least one metric is worse than in the original build, or a run of the end build failed.",
           "blocked": "\nBLOCKED: nothing is shown to be worse, but not every metric is shown to be better."}[result["verdict"]])


def readable(value, unit):
    """A number as a person writes it."""
    if value is None:
        return "-"
    if unit == "bytes" and abs(value) >= 1024:
        power = 2 if abs(value) >= 2**20 else 1
        return f"{value / 1024**power:,.1f} {' KM'[power]}iB"
    if unit.startswith("ms") and abs(value) >= 1000:
        return f"{value / 1000:,.2f} s{unit[2:]}"
    number = f"{value:,.0f}" if value == int(value) or abs(value) >= 100 else f"{value:.3g}"
    return f"{number}{'' if unit.startswith('%') else ' '}{unit}".strip()


TABLE = "| What | Metric | Where | Original | End | Better? |\n| --- | --- | --- | ---: | ---: | --- |"


def table_row(line):
    cells = [" / ".join(readable(value, line["unit"]) for value in line[side]) for side in ("reference", "end")]
    return f"| {line['topic']} | {line['about']} | {line['workload']} | {cells[0]} | {cells[1]} | {line['answer']} |"


def report_summary(result, free=None):
    """Markdown, so that it can go into the write-up as it is. `free` is a comparison without the CPU cap."""
    lines = rules.summary(result)
    print("| What the owner asked for | Better | Not better | Not shown |\n| --- | ---: | ---: | ---: |")
    for topic in dict.fromkeys(line["topic"] for line in lines):
        verdicts = [line["verdict"] for line in lines if line["topic"] == topic]
        good, bad = verdicts.count(rules.PASS), sum(verdict in (rules.FAIL, rules.EQUAL) for verdict in verdicts)
        print(f"| {topic} | {good} | {bad} | {len(verdicts) - good - bad} |")
    print("\nA time, a peak and a growth have two values: the usual one, and a slow or bad case. "
          "The answer is that of the worse one.")
    for title, passed in (("Not better, or not shown", False), ("Better", True)):
        chosen = [line for line in lines if (line["verdict"] == rules.PASS) is passed]
        if chosen:
            print("", f"**{title}**", "", TABLE, *map(table_row, chosen), sep="\n")
    if free:
        times = [line for line in rules.summary(free) if line["unit"] in ("ms", "1/s") and line["verdict"] != rules.MISSING]
        print("", "**The times without the CPU cap**", "", TABLE, *map(table_row, times), sep="\n")
    report_package(result["package"], 15)
    print()
    report_open(result)


def summary(args):
    """The pair under the cap, and next to it the times of a second pair of the same builds without the cap."""
    if len(args.reports) not in (2, 4):
        print("Give the original and the end report, and then the same two without the CPU cap if there are any",
              file=sys.stderr)
        return 2
    pairs = []
    for at in range(0, len(args.reports), 2):
        code = read_reports(argparse.Namespace(reference=args.reports[at], end=args.reports[at + 1]), pairs.append)
        if len(pairs) != at // 2 + 1:
            return code  # Not comparable, or a build against itself. That was printed.
    if len(pairs) == 2 and ([pair["cpu_percent"] for pair in pairs] != [10, 100] or pairs[0]["builds"] != pairs[1]["builds"]):
        print("Not comparable: the second pair must be the same builds, measured without the CPU cap", file=sys.stderr)
        return 2
    report_summary(*pairs)
    codes = [EXIT.get(pair["verdict"], 2) for pair in pairs]
    return 1 if 1 in codes else max(codes)


def report_package(package, most):
    files = package["files"][:most]
    if files:
        print(f"\n| The {len(files)} largest files of the package | Original | End |\n| --- | ---: | ---: |")
        for name, *sizes in files:
            print(f"| {name} | {' | '.join(readable(size, 'bytes') for size in sizes)} |")


EXIT = {rules.PASS: 0, rules.FAIL: 1}


def read_reports(args, show):
    """Compare two saved reports and show the result. Returns it, or the exit code when that was not possible."""
    try:
        result = rules.compare(load(args.reference), load(args.end))
    except rules.NotComparable as error:
        print(f"Not comparable: {error}", file=sys.stderr)
        return 2
    except Exception as error:  # Whatever is wrong with a file, it must not look like exit code 1, a worse build.
        print(f"Not comparable: a report is missing or not complete ({type(error).__name__})", file=sys.stderr)
        return 2
    try:
        if result["verdict"] == "itself":
            report_noise(result, getattr(args, "all", False))
        else:
            show(result)
    except OSError as error:
        print(f"The verdict is not shown or not saved. --json needs a new file ({type(error).__name__})", file=sys.stderr)
        return 2
    return EXIT.get(result["verdict"], 2)


def compare(args):
    def show(result):
        report_result(result, args.all)
        if args.all:
            report_package(result["package"], None)
        if args.json:
            with args.json.open("x", encoding="utf8") as stream:
                json.dump(result, stream, indent=1)
                stream.write("\n")

    return read_reports(args, show)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("plan", "run"):
        command = commands.add_parser(name)
        command.add_argument("--only", action="append", choices=rules.WORKLOADS, help="this workload. Can be repeated")
        command.add_argument("--blocks", type=int, default=BLOCKS, choices=range(1, 13), metavar="1-12",
                             help=f"blocks of four runs, {BLOCKS} by default. Fewer than 4 can only be a trial")
        if name == "run":
            command.add_argument("--build", action="append", default=[], metavar="NAME=FOLDER")
            command.add_argument("--out", type=Path, required=True)
            command.add_argument("--itself", action="store_true",
                                 help="measure the one build given in both places, for the noise of this computer")
        command.add_argument("--without-cpu-cap", action="store_true",
                             help="leave out the 10%% CPU cap, for times as in daily use. The other limits stay")
    command = commands.add_parser("look")
    command.add_argument("--seconds", type=int, default=60, choices=range(5, 3601), metavar="5-3600")
    command = commands.add_parser("compare")
    command.add_argument("reference", type=Path)
    command.add_argument("end", type=Path)
    command.add_argument("--all", action="store_true", help="also list the metrics that passed, and every file")
    command.add_argument("--json", type=Path, help="write every verdict to this new file")
    command = commands.add_parser("summary")
    command.add_argument("reports", type=Path, nargs="+", metavar="REPORT.json",
                         help="the original and the end report, then the same two without the CPU cap if there are any")
    args = parser.parse_args(argv)
    if args.command == "look":
        return look(args)
    if args.command == "compare":
        return compare(args)
    if args.command == "summary":
        return summary(args)
    names = [name for name in rules.WORKLOADS if not args.only or name in args.only]
    if args.command == "run":
        return run(args, names)
    plan(names, args.blocks, args.without_cpu_cap)
    return 0


if __name__ == "__main__":
    sys.exit(main())
