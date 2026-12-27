"""Offline Windows timing of idle local follow-ups, one host per variant.

Each host runs Act, Dry and Guide in order. Only Act starts a process cold.
Each mode gets a fresh session, then one first and 30 warm trials. New task
IDs force the Python bridge to use the overlay recap instead of saved memory.

Timers start at parsing the already prepared commands. Python stops preparing
at AgentPort.run with the assembled query. Rust stops at fresh planner consent.
Both then parse and handle Stop. No approval, model call, input or capture.
Host totals include fixtures, validation and pipe traffic outside the timers.
Pass --thai to both hosts for an explicit response language. The request
itself remains in English to distinguish the setting from inference.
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
from qa.bench_local_visual import JobMismatch, check_job, elapsed, offline, require, worker_job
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
GOAL = "What changed?"
REQUEST = "Check the draft."
SUMMARY = 'The draft says "Ready".'


def commands(mode, i, thai=False):
    task = f"{mode}-{i}"
    messages = (
        dict(dir="command", type="set_mode", mode=mode),
        dict(dir="command", type="follow_up", task=task, text=GOAL, ui=["confirm_picture"],
             previous_request=REQUEST, previous_summary=SUMMARY),
        dict(dir="command", type="stop", task=task),
    )
    if thai:
        messages[1]["language"] = "th"
    return tuple(json.dumps(msg, separators=(",", ":")) for msg in messages)


class BeforeModel:
    """Record when the bridge reaches the agent boundary and wait for Stop."""

    pending = None

    async def run(self, query, conversation_id, emit, authorize):
        self.pending = perf_counter_ns(), query
        try:
            await asyncio.Future()
        finally:
            self.pending = None


async def measure(session, agent, events, mode, i, parse, request_in, thai=False):
    task = f"{mode}-{i}"
    select, follow, stop = commands(mode, i, thai)
    start = perf_counter_ns()
    await session.handle(parse(select))
    await session.handle(parse(follow))
    # _begin schedules the worker. Record the timestamp inside the stub so
    # that the return trip to the benchmark isn't charged to preparation.
    await asyncio.sleep(0)
    ready, query = agent.pending
    if thai:
        from openskydive_bridge.preamble import language_named

        require(language_named(mode, query) == "Thai", "Missing response language")
    require(request_in(mode, query) == (
        f'Earlier in this task you were asked: "{REQUEST}". It ended with: "{SUMMARY}". '
        f'Carry on from there.\n\n{GOAL}'), "Missing or changed recap")
    require([json.loads(item) for item in events] == [dict(dir="event", type="thinking", task=task)],
            "Unexpected pre-model events")
    events.clear()
    stopping = perf_counter_ns()
    await session.handle(parse(stop))
    stopped = perf_counter_ns()
    require(agent.pending is None and [json.loads(item) for item in events] == [
        dict(dir="event", type="stopped", task=task)], "Unexpected stop")
    events.clear()
    return ready - start, stopped - stopping


async def reference():
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and not {"PATH", "VAYUN_TASK_POLICY"} & os.environ.keys()
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    # The asyncio proactor already owns its wakeup socket. No network or children.
    sys.addaudithook(offline)
    sys.path[:0] = [str(ROOT / "bridge"), str(Path(sys.executable).parent / "Lib/site-packages")]
    from openskydive_bridge.preamble import request_in
    from openskydive_bridge.protocol import encode_event, parse_command
    from openskydive_bridge.redact import Redactor
    from openskydive_bridge.scope import EveryApp
    from openskydive_bridge.session import Session

    scrub = Redactor.from_env({}).scrub
    events = []

    def emit(event):
        events.append(encode_event(event, scrub))

    def expect(phase):
        require(sys.stdin.readline(32) == phase + "\n", "Unexpected trial")

    thai = os.environ.get(THAI) == "1"
    print((READY + (b"_TH" if thai else b"")).decode(), flush=True)
    for mode in MODES:
        agent = BeforeModel()
        session = Session(agent, emit, scope=EveryApp())
        try:
            for name, trials in (("cold", range(1)), ("warm", range(1, WARM + 1))):
                phase = f"{mode}_{name}"
                expect(phase)
                times = [await measure(session, agent, events, mode, i, parse_command, request_in, thai) for i in trials]
                prepare, stop = zip(*times)
                report = dict(phase=phase, prepare_ns=prepare, stop_ns=stop)
                print(RESULT.decode() + json.dumps(report, separators=(",", ":")), flush=True)
        finally:
            await session.close()
        require(not events, "Extra event on session close")
    expect("quit")
    require(not sys.stdin.read(1), "Unexpected extra input")
    print(CLOSED.decode(), flush=True)


def command(home, rust, thai=False):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BRIDGE_DIR=str(home / "absent"))
    env[MARKER] = "1"
    if thai:
        env[THAI] = "1"
    if rust is None:
        exe = ROOT / "src-tauri/target/release/bridge/runtime/python.exe"
        require(exe.is_file(), "Expected the staged Windows interpreter")
        return env, [str(exe), "-I", "-B", "-S", str(Path(__file__).resolve()), "--worker"]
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


async def exercise(process, launch, rust, sample, read_job, thai=False):
    stream = process.stdout
    first = await line(stream)
    if rust and first == b"running 1 test":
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
            require(process.pid in ids and len(ids) == 1 + stats["console"] and stats["python"] == int(not rust)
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
    if rust:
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
                report = await exercise(process, start, rust is not None, sample, read_job, thai)
            require(not any(home.iterdir()), "Unexpected worker files")
            return dict(process_create_ms=created, **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--reference", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    parser.add_argument("--thai", action="store_true", help="Set Thai as the reply language in the isolated worker")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    variant = "reference" if args.reference else "rust"
    data = asyncio.run(trial(args.rust, sample, args.thai))
    if args.thai:
        data["language"] = "th"
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    for mode in MODES:
        warm = data["phases"][f"{mode}_warm"]
        print(variant, mode, "median ns", warm["prepare_ns"]["median"], "stop ns", warm["stop_ns"]["median"])


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--worker"]:
            asyncio.run(reference())
        else:
            main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        sys.exit("Offline local follow-up benchmark failed.")
