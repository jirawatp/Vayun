"""One Windows bridge launch per invocation, fake Agent and read-only fake Drive.

Run --python and --rust PATH separately under the Windows resource limiter.
The caller spaces the two launches. Each report checks the same protocol trace
independently. "Cold" starts at process creation, without flushing OS caches.
"""

import argparse
import asyncio
from collections import Counter
import json
from math import ceil
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter_ns, time_ns


ROOT = next(p for p in Path(__file__).resolve().parents if (p / "qa/bench_mcp_handoff.py").is_file())
sys.path.insert(0, str(ROOT / "qa"))
from bench_mcp_handoff import sample

BUILD = ROOT / "build"
TITLES = ("Reading the window", "Opening the File menu", "Clicking Export", "Checking the saved file")
READ = "Read the demo window"
CODE = "computer.read()"
AGENTS = 8  # after the first completion
READS = 30  # after the first observation


def elapsed(start):
    return (perf_counter_ns() - start) / 1_000_000


def distribution(values):
    return dict(samples=values, median=median(values), p95=sorted(values)[ceil(.95 * len(values)) - 1])


def command(home, rust):
    # Keep credentials, run logs, user config and any real driver out of the trial.
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "COMSPEC", "PATH") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA",
                              "VAYUN_HOME"), str(home)))
    env.update(OTEL_SDK_DISABLED="true", VAYUN_BRIDGE_DIR=str(home / "absent"))
    if rust is not None:
        runtime = "native"
        env["VAYUN_BENCH_CLOCK"] = "1"
        argv = [str(rust.resolve(strict=True)), "--native-bridge"]
    else:
        # Prefer the standalone interpreter to avoid the Windows venv redirector.
        # In both cases run the current checkout, never a stale staged source tree.
        exe = ROOT / "src-tauri/target/release/bridge/runtime/python.exe"
        runtime = "staged"
        if not exe.is_file():
            exe = ROOT / "bridge/.venv/Scripts/python.exe"
            runtime = "venv"
        env.update(PYTHONPATH=str(ROOT / "bridge"), PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1")
        argv = [str(exe.resolve(strict=True)), "-s", "-P", "-m", "openskydive_bridge"]
    return runtime, [*argv, "--fake", "--step-delay", "0", "--confirm-all"], env


class Bridge:
    def __init__(self, process):
        self.process = process
        self.counts = {direction: Counter() for direction in ("command", "event", "reply")}

    async def send(self, kind, task, **fields):
        message = dict(dir="command", type=kind, task=task, **fields)
        self.process.stdin.write(json.dumps(message, separators=(",", ":")).encode() + b"\n")
        await self.process.stdin.drain()
        self.counts["command"][kind] += 1

    async def expect(self, kind, **fields):
        line = await self.process.stdout.readline()
        if not line:
            raise RuntimeError(f"Bridge closed before {kind}")
        try:
            message = json.loads(line)
        except ValueError:
            raise RuntimeError(f"Invalid JSON while waiting for {kind}") from None
        direction = "reply" if kind == "step_result" else "event"
        expected = dict(dir=direction, type=kind, **fields)
        if not isinstance(message, dict) or any(
            type(message.get(key)) is not type(value) or message[key] != value
            for key, value in expected.items()
        ):
            # Never echo child output, even on an unexpected reply.
            raise RuntimeError(f"Invalid {kind} at occurrence {self.counts[direction][kind] + 1}")
        self.counts[direction][kind] += 1
        return message

    async def agent(self, task, start):
        await self.send("start", task, text="Export this report as a PDF", mode="act")
        await self.expect("thinking", task=task)
        first = elapsed(start)
        approvals = set()
        for n, title in enumerate(TITLES, 1):
            if n in (2, 3):
                ask = await self.expect("confirm", task=task)
                if (not all(isinstance(ask.get(k), str) and ask[k].strip() for k in ("id", "question", "allow"))
                        or ask["id"] in approvals):
                    raise RuntimeError("Invalid fake Agent approval")
                approvals.add(ask["id"])
                await self.send("answer", task, id=ask["id"], allow=True)
            await self.expect("step", task=task, n=n, title=title, dry=False)
            await self.expect("thinking", task=task)
        await self.expect("done", task=task, steps=4, summary="Finished all 4 steps")
        return first, elapsed(start)

    async def observe(self, n):
        step_id = f"s{n}"
        start = perf_counter_ns()
        await self.send("step", "d1", id=step_id, title=READ, code=CODE)
        await self.expect("step", task="d1", n=n, title=READ, dry=False)
        await self.expect("thinking", task="d1")
        await self.expect("step_result", id=step_id, outcome="ran", is_error=False,
                          content=[dict(type="text", text=f"Demo: nothing was clicked. Would have run:\n{CODE}")])
        return elapsed(start)


async def exercise(process, launch, runtime, drive_only):
    bridge = Bridge(process)
    snapshots = {}
    roots = {process.pid: None}

    def snapshot(stage):
        # Keep Windows process enumeration outside the measured round trips.
        totals, ids = sample(roots)
        if process.pid not in ids:
            raise RuntimeError("Bridge exited during measurement")
        if (runtime == "native") != (totals["python"] == 0):
            raise RuntimeError("Unexpected Python process count in the bridge tree")
        if runtime != "venv" and len(ids) != 1 + totals["console"]:
            raise RuntimeError("Unexpected subprocess in the bridge tree")
        roots.update(ids)
        snapshots[stage] = totals

    if not drive_only:
        first, done = await bridge.agent("a0", launch)
        snapshot("cold_agent")
        warm = [await bridge.agent(f"a{i}", perf_counter_ns()) for i in range(1, AGENTS + 1)]
        snapshot("warm_agent")

    start = launch if drive_only else perf_counter_ns()
    await bridge.send("drive", "d1", text=READ, mode="dry")
    await bridge.expect("thinking", task="d1")
    drive = dict(start=elapsed(start))
    drive["first_read"] = await bridge.observe(1)
    drive["start_to_first_read"] = elapsed(start)
    snapshot("first_drive")
    reads = [await bridge.observe(n) for n in range(2, READS + 2)]
    snapshot("warm_drive")
    start = perf_counter_ns()
    await bridge.send("finish", "d1", summary=READ)
    await bridge.expect("done", task="d1", steps=READS + 1, summary=READ)
    drive["finish"] = elapsed(start)
    snapshot("finished")

    start = perf_counter_ns()
    process.stdin.close()
    if await process.stdout.readline() or await process.wait() != 0:
        raise RuntimeError("Bridge did not shut down cleanly")
    close_ms = elapsed(start)
    leftover, _ = sample(roots)
    if leftover["processes"]:
        raise RuntimeError("Bridge left a child running")
    cpu_ms = {}
    previous = 0
    for stage, totals in snapshots.items():
        cpu_ms[stage] = totals["cpu_ms"] - previous
        previous = totals["cpu_ms"]
    if drive_only:
        return dict(cold_ms=dict(first_response=drive["start"], first_read=drive["start_to_first_read"]),
                    warm_ms=dict(drive_read=distribution(reads)), drive_ms=drive, close_ms=close_ms,
                    snapshots=snapshots, cpu_ms=cpu_ms, counts=bridge.counts, leftover_processes=0)
    return dict(
        cold_ms=dict(first_response=first, agent_done=done),
        warm_ms=dict(agent_first_response=distribution([row[0] for row in warm]),
                     agent_done=distribution([row[1] for row in warm]), drive_read=distribution(reads)),
        drive_ms=drive, close_ms=close_ms, snapshots=snapshots, cpu_ms=cpu_ms,
        counts=bridge.counts, leftover_processes=leftover["processes"],
    )


async def trial(home, rust, drive_only):
    runtime, argv, env = command(home, rust)
    wall = time_ns()
    launch = perf_counter_ns()
    process = await asyncio.create_subprocess_exec(
        *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE if rust else subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    created = elapsed(launch)
    try:
        async with asyncio.timeout(60):
            report = await exercise(process, launch, runtime, drive_only)
        if rust:
            report["process_create_ms"] = created
            # The optional child clock is emitted only in offline benchmark mode.
            # Never persist raw diagnostics or a wall-clock timestamp.
            marker = await process.stderr.readline()
            if marker.startswith(b"native-entry-ns ") and marker[16:].strip().isdigit():
                delta = (int(marker[16:]) - wall) / 1_000_000
                if 0 <= delta <= report["cold_ms"]["first_response"]:
                    report["entry_ms"] = delta
        return dict(runtime=runtime, **report)
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--python", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--cold-drive", action="store_true", help="Use a fresh process for the first Drive observation")
    parser.add_argument("--repeat", action="store_true", help="Save a separately paced fresh-process check")
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Windows process counters are required")
    variant = "python" if args.python else "rust"
    BUILD.mkdir(exist_ok=True)
    suffix = "-drive" if args.cold_drive else ""
    if args.repeat:
        suffix += "-repeat"
    path = BUILD / f"native-{variant}{suffix}.json"
    with tempfile.TemporaryDirectory(dir=BUILD) as folder:
        report = asyncio.run(trial(Path(folder), args.rust, args.cold_drive))
        pending = Path(folder) / path.name
        pending.write_text(json.dumps(dict(variant=variant, **report), indent=2) + "\n", encoding="utf8")
        pending.replace(path)
    print(path.name, "first response ms", round(report["cold_ms"]["first_response"], 3),
          "warm Agent median ms", report["warm_ms"].get("agent_done", {}).get("median"),
          "warm Drive median ms", round(report["warm_ms"]["drive_read"]["median"], 3))


if __name__ == "__main__":
    main()
