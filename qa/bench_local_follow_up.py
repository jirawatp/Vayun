"""Offline Windows timing of idle local follow-ups in the Rust test host.

The host runs Act, Dry and Guide in order. Only Act starts a process cold.
Each mode gets a fresh session, then one first and 30 warm trials, each with
a new task ID.

Timers start at parsing the already prepared commands and stop at fresh planner
consent. The host then parses and handles Stop. No approval, model call, input
or capture. Host totals include fixtures, validation and pipe traffic outside
the timers. Pass --thai for an explicit response language. The request itself
remains in English to distinguish the setting from inference.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_local_visual import JobMismatch, check_job, elapsed, require, worker_job
from qa.bench_private_drive import PROFILE, line

BUILD = ROOT / "build"
TEST = "native_agent::tests::local_follow_up_benchmark"
MARKER = "VAYUN_BENCH_LOCAL_FOLLOW_UP"
THAI = "VAYUN_BENCH_FOLLOW_UP_THAI"
READY = b"VAYUN_FOLLOW_UP_READY"
RESULT = b"VAYUN_FOLLOW_UP_RESULT "
CLOSED = b"VAYUN_FOLLOW_UP_CLOSED"
MODES = ("act", "dry", "guide")
WARM = 30


def command(home, rust, thai=False):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env["NoDefaultCurrentDirectoryInExePath"] = "1"
    env[MARKER] = "1"
    if thai:
        env[THAI] = "1"
    exe = rust.resolve(strict=True)
    require(exe.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", exe.name.lower()),
            "Expected the reviewed Windows library test executable")
    return env, [str(exe), "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1", "--format=terse"]


def timings(raw, phase, count):
    from math import ceil
    from statistics import median

    def unique(pairs):
        require(len(dict(pairs)) == len(pairs), "Duplicate report field")
        return dict(pairs)

    require(raw.startswith(RESULT) and len(raw) <= 2048, "Missing or oversized result")
    data = json.loads(raw[len(RESULT):], object_pairs_hook=unique)
    require(type(data) is dict and data.keys() == {"phase", "prepare_ns", "stop_ns"}
            and data["phase"] == phase, "Unexpected benchmark report")
    result = {}
    for key in ("prepare_ns", "stop_ns"):
        values = data[key]
        require(type(values) is list and len(values) == count
                and all(type(t) is int and 0 < t < 60_000_000_000 for t in values), "Unexpected timing")
        result[key] = dict(samples=values, median=median(values), p95=sorted(values)[ceil(.95 * count) - 1])
    return result


async def exercise(process, launch, sample, read_job, thai=False):
    stream = process.stdout
    first = await line(stream)
    if first == b"running 1 test":
        first = await line(stream)
    require(first == (READY + (b"_TH" if thai else b"")), "Missing or mismatched worker greeting")
    ready = elapsed(launch)
    roots = {process.pid: None}
    phases, snapshots = {}, {}
    previous = 0
    for mode in MODES:
        for name, count in (("cold", 1), ("warm", WARM)):
            phase = f"{mode}_{name}"
            start = perf_counter_ns()
            process.stdin.write((phase + "\n").encode())
            await process.stdin.drain()
            raw = await line(stream)
            wall = elapsed(start)
            if not phases:
                first_trial = elapsed(launch)
            stats, ids = sample(roots, driver_counts=True)
            require(process.pid in ids and len(ids) == 1 + stats["console"] and not stats["python"]
                    and not any(stats[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                    "Unexpected process tree")
            require(not phases or roots == ids, "Worker changed")
            await check_job(read_job, stats["console"])
            roots.update(ids)
            require(stats["cpu_ms"] >= previous, "Invalid CPU counter")
            phases[phase] = dict(wall_ms=wall, cpu_ms=stats["cpu_ms"] - previous, **timings(raw, phase, count))
            snapshots[phase] = stats
            previous = stats["cpu_ms"]

    start = perf_counter_ns()
    process.stdin.write(b"quit\n")
    await process.stdin.drain()
    process.stdin.close()
    require(await line(stream) == CLOSED, "Missing shutdown marker")
    result = await line(stream)
    if result == b".":
        result = await line(stream)
    require(result.startswith(b"test result: ok. 1 passed; 0 failed;"), "Missing Rust test")
    for _ in range(4):
        tail = await stream.readline()
        if not tail:
            break
        require(not tail.strip(), "Unexpected trailing output")
    else:
        raise ValueError("Excessive output")
    require(await process.wait() == 0, "Unexpected worker exit")
    await check_job(read_job, snapshots["guide_warm"]["console"], finished=True)
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker or child survived shutdown")
    return dict(trace="idle_local_follow_up", ready_ms=ready, launch_through_first_trial_ms=first_trial,
                phases=phases, snapshots=snapshots, close_ms=close_ms, leftover_processes=0)


async def trial(rust, sample, thai=False):
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = command(home, rust, thai)
        read_job = worker_job()
        start = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=4096)
        created = elapsed(start)
        try:
            async with asyncio.timeout(60):
                report = await exercise(process, start, sample, read_job, thai)
            require(not any(home.iterdir()), "Unexpected worker files")
            return dict(process_create_ms=created, **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--rust", type=Path, metavar="EXE", required=True)
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    parser.add_argument("--thai", action="store_true", help="Set Thai as the reply language in the isolated worker")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    data = asyncio.run(trial(args.rust, sample, args.thai))
    if args.thai:
        data["language"] = "th"
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant="rust", **data), output, indent=2)
        output.write("\n")
    for mode in MODES:
        warm = data["phases"][f"{mode}_warm"]
        print(mode, "median ns", warm["prepare_ns"]["median"], "stop ns", warm["stop_ns"]["median"])


if __name__ == "__main__":
    try:
        main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        sys.exit("Offline local follow-up benchmark failed.")
