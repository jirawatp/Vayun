"""One isolated Windows Agent host per invocation with saved early start and no microphone.

Run --reference EXE on the previous release test host and --rust EXE on the
updated host. After bridge preparation, each Drive task rejects a competing Drive
while busy, then stops. Space launches externally.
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
BUILD = ROOT / "build"
TEST = "app::drive_bench::quiet_drive"
PROFILE = ("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "VAYUN_HOME")
WARM = 30


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def elapsed(start):
    return (perf_counter_ns() - start) / 1_000_000


async def line(stream):
    # Only bounded blank lines are allowed around libtest framing and markers.
    for _ in range(4):
        raw = await stream.readline()
        require(raw.endswith(b"\n") and len(raw) <= 2048, "Missing or oversized test output")
        value = raw[:-1].removesuffix(b"\r")
        if value:
            return value
    raise RuntimeError("Excessive test framing")


async def finish(process):
    process.stdin.write(b"quit\n")
    await process.stdin.drain()
    process.stdin.close()
    require(await line(process.stdout) == b"VAYUN_QUIET_CLOSED", "Missing teardown marker")
    text = await line(process.stdout)
    if text == b".":
        text = await line(process.stdout)
    require(re.fullmatch(rb"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; "
                         rb"[0-9]+ filtered out; finished in [0-9]+\.[0-9]+s", text),
            "Expected exactly one passing test")
    for _ in range(4):
        tail = await process.stdout.readline()
        if not tail:
            break
        require(tail in (b"\n", b"\r\n"), "Unexpected trailing output")
    else:
        raise RuntimeError("Excessive trailing output")
    require(await process.wait() == 0, "Host failed")


async def exercise(process, launch, variant, sample):
    roots = {process.pid: None}
    snapshots, cpu_ms = {}, {}
    previous = 0

    def snapshot(stage):
        nonlocal previous
        stats, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and stats["python"] == int(variant == "reference")
                and len(ids) == 1 + stats["python"] + stats["console"]
                and not any(stats[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected process tree at " + stage)
        require(stage == "ready" or ids == roots, "Worker changed")
        roots.update(ids)
        require(stats["cpu_ms"] >= previous, "Invalid CPU counter")
        cpu_ms[stage] = stats["cpu_ms"] - previous
        previous = stats["cpu_ms"]
        snapshots[stage] = stats

    async def batch(phase, count):
        start = perf_counter_ns()
        process.stdin.write(phase + b"\n")
        await process.stdin.drain()
        raw = await line(process.stdout)
        wall = elapsed(start)
        prefix = b"VAYUN_QUIET_" + phase.upper() + b" "
        require(raw.startswith(prefix), "Missing timing marker")
        ns = json.loads(raw[len(prefix):])
        require(type(ns) is list and len(ns) == count
                and all(type(t) is int and 0 < t < 60_000_000_000 for t in ns), "Invalid timing array")
        return [t / 1_000_000 for t in ns], wall

    require(await line(process.stdout) == b"running 1 test", "Expected one libtest host")
    require(await line(process.stdout) == b"VAYUN_QUIET_READY", "Missing ready marker")
    ready_ms = elapsed(launch)
    snapshot("ready")
    cold, cold_wall = await batch(b"cold", 1)
    # Includes the ready snapshot. The host's cold task timer excludes it.
    through_cold = elapsed(launch)
    snapshot("cold")
    warm, warm_wall = await batch(b"warm", WARM)
    snapshot("warm")
    start = perf_counter_ns()
    await asyncio.sleep(1)
    idle_ms = elapsed(start)
    snapshot("idle")
    start = perf_counter_ns()
    await finish(process)
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker survived teardown")
    return dict(trace="quiet_drive", tasks=1 + WARM, busy_refusals=1 + WARM, stopped=1 + WARM,
                ready_ms=ready_ms, launch_through_cold_ms=through_cold, cold_ms=cold[0], cold_wall_ms=cold_wall,
                warm_ms=dict(samples=warm, median=median(warm), p95=sorted(warm)[ceil(.95 * WARM) - 1],
                             wall_ms=warm_wall),
                idle_ms=idle_ms, close_ms=close_ms, cpu_ms=cpu_ms, snapshots=snapshots,
                launch_exit_code=process.returncode, leftover_processes=0)


async def trial(host, variant):
    from qa.bench_mcp_handoff import sample
    from qa.bench_remote_demo import guard, headroom

    guard()
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR")}
        env.update(dict.fromkeys(PROFILE, str(home)))
        env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BENCH_QUIET_DRIVE=variant)
        headroom()
        launch = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            str(host), "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1", "--format=terse",
            cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=4096)
        created = elapsed(launch)
        try:
            async with asyncio.timeout(60):
                report = await exercise(process, launch, variant, sample)
            require(not any(home.iterdir()), "Unexpected worker files")
            return dict(process_create_ms=created, **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--reference", type=Path, metavar="EXE")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    host = (args.reference or args.rust).resolve(strict=True)
    require(host.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", host.name.lower()),
            "Expected a vayun_lib Windows test host")
    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not os.path.lexists(args.out),
            "Choose a new JSON report")
    variant = "reference" if args.reference else "rust"
    data = asyncio.run(trial(host, variant))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    print(variant, "ready ms", data["ready_ms"], "cold ms", data["cold_ms"],
          "warm median ms", data["warm_ms"]["median"], "close ms", data["close_ms"])


if __name__ == "__main__":
    main()
