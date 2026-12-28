"""One isolated Windows host per variant for the local Dry plan or MCP Handoff.

One cold and 30 warm trials each parse a start, a fresh follow-up with
recap, and a Stop after the synthetic planner has entered its pending state.
The first two operations each preview click, key and type. No transport,
model, desktop or credentials. Operation timers exclude validation and
pipe traffic. Launch through the first trial includes all three operations.

Add --handoff on both sides to omit the local follow-up. Each trial
previews three steps and stops a separate pending task. The Rust host
checks the MCP disclosure and supplies a synthetic response to the
offline consent prompt. Neither host connects an MCP client.

Run --reference and --rust EXE separately with new --out JSON paths.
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
from qa.bench_local_visual import JobMismatch, elapsed, offline, require, worker_job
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
GOAL = "Export this report as a PDF"
FOLLOW = "Show the export steps again"
SUMMARY = "Previewed 3 steps. No input was sent."
PAYLOAD = "never-display-input"
STEPS = (
    ("Preview a click", "app.element(3).click()"),
    ("Preview a key press or shortcut", "computer.press_key('tab')"),
    ("Preview typing in the focused field", f"app.type_text('{PAYLOAD}')"),
)
TIMERS = ("start_ns", "follow_ns", "stop_ns")
HANDOFF_TIMERS = ("start_ns", "stop_ns")


def commands(i, *, handoff=False):
    messages = [dict(type="start", task=f"dry-{i}", mode="dry", text=GOAL, ui=["confirm_picture"])]
    if not handoff:
        messages.extend((
            dict(type="set_mode", mode="dry"),
            dict(type="follow_up", task=f"follow-{i}", text=FOLLOW, ui=["confirm_picture"],
                 previous_request=GOAL, previous_summary=SUMMARY),
        ))
    messages.extend((
        dict(type="start", task=f"cancel-{i}", mode="dry", text=GOAL, ui=["confirm_picture"]),
        dict(type="stop", task=f"cancel-{i}"),
    ))
    return tuple(json.dumps(dict(dir="command", **msg), separators=(",", ":")) for msg in messages)


class PreviewAgent:
    """The Session's real Dry gate must refuse all three proposals. Never execute a call."""

    def __init__(self, refused):
        self.refused = refused
        self.pending = asyncio.Event()
        self.block = self.cancelled = False
        self.queries = []

    async def run(self, query, conversation_id, on_event, authorize):
        self.queries.append(query)
        if self.block:
            self.pending.set()
            try:
                await asyncio.Future()
            except asyncio.CancelledError:
                self.cancelled = True
                raise
            finally:
                self.pending.clear()
        for title, code in STEPS:
            require(await authorize(title, code) == self.refused, "Expected a dry refusal")
        return SUMMARY


def verify(events, task, *, preview=False, stopped=False):
    expected = [dict(dir="event", type="thinking", task=task)]
    if preview:
        expected.extend(dict(dir="event", type="step", task=task, n=n, title=title, dry=True)
                        for n, (title, _) in enumerate(STEPS, 1))
        expected.append(dict(dir="event", type="done", task=task, summary=SUMMARY, steps=3))
    if stopped:
        expected.append(dict(dir="event", type="stopped", task=task))
    require(all(PAYLOAD not in item for item in events), "Unexpected preview payload")
    actual = [json.loads(item) for item in events]
    require(json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True), "Unexpected dry trace")


async def measure(session, agent, events, finished, i, parse, request_in, *, handoff=False):
    start, *continuation, pending, stop = commands(i, handoff=handoff)
    samples = []
    previews = [(f"dry-{i}", (start,), GOAL)]
    if not handoff:
        recap = f'Earlier in this task you were asked: "{GOAL}". It ended with: "{SUMMARY}". Carry on from there.\n\n{FOLLOW}'
        previews.append((f"follow-{i}", continuation, recap))
    for task, messages, expected in previews:
        began = perf_counter_ns()
        for message in messages:
            await session.handle(parse(message))
        await finished.wait()
        samples.append(perf_counter_ns() - began)
        verify(events, task, preview=True)
        require(len(agent.queries) == 1 and request_in("dry", agent.queries.pop()) == expected,
                "Unexpected dry task or recap")
        events.clear()
        finished.clear()

    agent.block, agent.cancelled = True, False
    await session.handle(parse(pending))
    await agent.pending.wait()
    verify(events, f"cancel-{i}")
    require(len(agent.queries) == 1 and request_in("dry", agent.queries.pop()) == GOAL, "Changed cancel task")
    began = perf_counter_ns()
    await session.handle(parse(stop))
    samples.append(perf_counter_ns() - began)
    require(agent.cancelled and not agent.pending.is_set(), "Pending planner was not cancelled")
    verify(events, f"cancel-{i}", stopped=True)
    agent.block = False
    events.clear()
    finished.clear()
    return samples


async def reference(*, handoff=False):
    marker = HANDOFF_MARKER if handoff else MARKER
    require(sys.platform == "win32" and sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(marker) == "1" and not {"PATH", "VAYUN_TASK_POLICY"} & os.environ.keys()
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    # Install after asyncio creates its private wakeup socket. Deny networking and children.
    sys.addaudithook(offline)
    sys.path[:0] = [str(ROOT / "bridge"), str(Path(sys.executable).parent / "Lib/site-packages")]
    from openskydive_bridge.authorizer import NOT_RUN
    from openskydive_bridge.preamble import request_in
    from openskydive_bridge.protocol import encode_event, parse_command
    from openskydive_bridge.redact import Redactor
    from openskydive_bridge.scope import EveryApp
    from openskydive_bridge.session import Session

    scrub = Redactor.from_env({}).scrub
    events = []
    finished = asyncio.Event()

    def emit(event):
        events.append(encode_event(event, scrub))
        if event.type in ("done", "failed", "stopped", "confirm", "paused"):
            finished.set()

    def expect(phase):
        require(sys.stdin.readline(32) == phase + "\n", "Unexpected trial")

    agent = PreviewAgent(NOT_RUN["dry"])
    session = Session(agent, emit, scope=EveryApp())
    print(READY.decode(), flush=True)
    try:
        for phase, trials in (("cold", range(1)), ("warm", range(1, WARM + 1))):
            expect(phase)
            rows = [await measure(session, agent, events, finished, i, parse_command, request_in, handoff=handoff)
                    for i in trials]
            report = dict(zip(HANDOFF_TIMERS if handoff else TIMERS, zip(*rows), strict=True), phase=phase)
            print(RESULT.decode() + json.dumps(report, separators=(",", ":")), flush=True)
    finally:
        await session.close()
    require(not events and not agent.pending.is_set(), "Incomplete session close")
    expect("quit")
    require(not sys.stdin.read(1), "Unexpected extra input")
    print(CLOSED.decode(), flush=True)


def command(home, rust, *, handoff=False):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BRIDGE_DIR=str(home / "absent"))
    env[HANDOFF_MARKER if handoff else MARKER] = "1"
    if rust is None:
        exe = ROOT / "src-tauri/target/release/bridge/runtime/python.exe"
        require(exe.is_file() and not exe.is_symlink(), "Expected the staged Windows interpreter")
        worker = "--handoff-worker" if handoff else "--worker"
        return env, [str(exe), "-I", "-B", "-S", str(Path(__file__).resolve()), worker]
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


async def exercise(process, launch, rust, sample, read_job, *, handoff=False):
    audit = LaunchAudit(read_job)
    stream = process.stdout
    first = await line(stream)
    if rust and first == b"running 1 test":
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
        require(process.pid in ids and len(ids) == 1 + stats["console"] and stats["python"] == int(not rust)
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
                report = await exercise(process, start, rust is not None, sample, read_job, handoff=handoff)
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
    parser.add_argument("--handoff", action="store_true", help="MCP Dry Handoff without local context")
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    variant = "reference" if args.reference else "rust"
    data = asyncio.run(trial(args.rust, sample, handoff=args.handoff))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    reject_failed_report(data)
    warm = data["phases"]["warm"]
    timers = HANDOFF_TIMERS if args.handoff else TIMERS
    print(variant, "warm median ns", {timer: warm[timer]["median"] for timer in timers})


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--worker"]:
            asyncio.run(reference())
        elif sys.argv[1:] == ["--handoff-worker"]:
            asyncio.run(reference(handoff=True))
        else:
            main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        sys.exit("Offline local dry plan benchmark failed.")
