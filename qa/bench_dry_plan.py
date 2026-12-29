"""One isolated Windows test host for the local Dry plan or MCP Handoff.

One cold and 30 warm trials each parse a start, a fresh follow-up with
recap, and a Stop after the synthetic planner has entered its pending state.
The first two operations each preview click, key and type. No transport,
model, desktop or credentials. Operation timers exclude validation and
pipe traffic. Launch through the first trial includes all three operations.

Add --handoff to omit the local follow-up. Each trial previews three steps
and stops a separate pending task. The host checks the MCP disclosure and
supplies a synthetic response to the offline consent prompt. It connects no
MCP client.

Space the launches externally. This measures session work, not Tauri
startup, provider latency or the installed application's resource use.
"""

import argparse
import asyncio
import json
from math import ceil
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_local_visual import JobMismatch, elapsed, require, worker_job
from qa.bench_private_drive import LaunchAudit, PROFILE, line, reject_failed_report

BUILD = ROOT / "build"
TEST = "native_agent::tests::dry_plan_benchmark"
MARKER = "VAYUN_BENCH_DRY_PLAN"
HANDOFF_TEST = "native_agent::dry_handoff_bench::dry_handoff_benchmark"
HANDOFF_MARKER = "VAYUN_BENCH_DRY_HANDOFF"
READY = b"VAYUN_DRY_READY"
RESULT = b"VAYUN_DRY_RESULT "
CLOSED = b"VAYUN_DRY_CLOSED"
WARM = 30
TIMERS = ("start_ns", "follow_ns", "stop_ns")
HANDOFF_TIMERS = ("start_ns", "stop_ns")


def command(home, rust, *, handoff=False):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env["NoDefaultCurrentDirectoryInExePath"] = "1"
    env[HANDOFF_MARKER if handoff else MARKER] = "1"
    exe = rust.resolve(strict=True)
    require(exe.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", exe.name.lower()),
            "Expected the reviewed Windows library test executable")
    test = HANDOFF_TEST if handoff else TEST
    return env, [str(exe), "--ignored", "--exact", test, "--nocapture", "--test-threads=1", "--format=terse"]


def timings(raw, phase, count, *, handoff=False):
    def unique(pairs):
        require(len(dict(pairs)) == len(pairs), "Duplicate report field")
        return dict(pairs)

    require(raw.startswith(RESULT) and len(raw) <= 2048, "Missing or oversized result")
    data = json.loads(raw[len(RESULT):], object_pairs_hook=unique)
    timers = HANDOFF_TIMERS if handoff else TIMERS
    require(type(data) is dict and data.keys() == {"phase", *timers}
            and data["phase"] == phase, "Unexpected benchmark report")
    result = {}
    for key in timers:
        values = data[key]
        require(type(values) is list and len(values) == count
                and all(type(t) is int and 0 < t < 60_000_000_000 for t in values), "Unexpected timing")
        result[key] = dict(samples=values, median=median(values), p95=sorted(values)[ceil(.95 * count) - 1])
    return result


async def exercise(process, launch, sample, read_job, *, handoff=False):
    audit = LaunchAudit(read_job)
    stream = process.stdout
    first = await line(stream)
    if first == b"running 1 test":
        first = await line(stream)
    require(first == READY, "Missing worker greeting")
    ready = elapsed(launch)
    roots = {process.pid: None}
    phases, snapshots = {}, {}
    previous = 0
    for phase, count in (("cold", 1), ("warm", WARM)):
        start = perf_counter_ns()
        process.stdin.write((phase + "\n").encode())
        await process.stdin.drain()
        raw = await line(stream)
        wall = elapsed(start)
        if phase == "cold":
            first_trial = elapsed(launch)
        stats, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + stats["console"] and not stats["python"]
                and not any(stats[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected process tree")
        require(not phases or roots == ids, "Worker changed")
        await audit.check(phase, stats["console"])
        roots.update(ids)
        require(stats["cpu_ms"] >= previous, "Invalid CPU counter")
        phases[phase] = dict(wall_ms=wall, cpu_ms=stats["cpu_ms"] - previous,
                             **timings(raw, phase, count, handoff=handoff))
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
    await audit.check("closed", snapshots["warm"]["console"])
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker or child survived shutdown")
    trace = "mcp_dry_handoff" if handoff else "local_dry_plan"
    return dict(trace=trace, ready_ms=ready, launch_through_first_trial_ms=first_trial,
                phases=phases, snapshots=snapshots, close_ms=close_ms, leftover_processes=0, **audit.report())


async def trial(rust, sample, *, handoff=False):
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = command(home, rust, handoff=handoff)
        read_job = worker_job()
        start = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=4096)
        created = elapsed(start)
        try:
            async with asyncio.timeout(60):
                report = await exercise(process, start, sample, read_job, handoff=handoff)
            require(not any(home.iterdir()), "Unexpected worker files")
            return dict(process_create_ms=created, **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--rust", type=Path, metavar="EXE", required=True)
    parser.add_argument("--handoff", action="store_true", help="MCP Dry Handoff without local context")
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    data = asyncio.run(trial(args.rust, sample, handoff=args.handoff))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant="rust", **data), output, indent=2)
        output.write("\n")
    reject_failed_report(data)
    warm = data["phases"]["warm"]
    timers = HANDOFF_TIMERS if args.handoff else TIMERS
    print("warm median ns", {timer: warm[timer]["median"] for timer in timers})


if __name__ == "__main__":
    try:
        main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        sys.exit("Offline local dry plan benchmark failed.")
