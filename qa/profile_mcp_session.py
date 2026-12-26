"""Offline Windows diagnostic. Profile the pipe and loopback boundaries across 128 tasks."""

import argparse
import asyncio
from collections import defaultdict
from contextlib import AsyncExitStack
import hashlib
import json
from math import ceil
from pathlib import Path
from statistics import median
import sys
import tempfile
from time import perf_counter_ns as now, time_ns

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_decision import (BEGIN, BUILD, CASES, CHOICES, FIXED, FakeApp, Inbox, SCRIPTS, TOOLS,
                                VISUAL, isolated, launch, respond, sample, until)

CYCLES = 128


class Arrival(Inbox):
    def append(self, message):
        if not self:
            self.first = now()
        super().append(message)


class Probe(FakeApp):
    """Only retain aggregate durations. No trace fields on the protocol or inside the server."""

    sent = None

    async def _tell(self, writer, text):
        self.sent = now()
        await super()._tell(writer, text)


def quantiles(data):
    return {key: {"n": len(times), "median": median(times), "p95": sorted(times)[ceil(.95 * len(times)) - 1]}
            for key, times in data.items()}


async def trial(path, handoff, *, single=False):
    samples, clients, pids = {}, [], {}
    spans = defaultdict(list)

    def mark(key, left, right):
        assert right >= left
        spans[key].append(round((right - left) / 1e6, 6))

    def snapshot(cycle):
        data, observed = sample(c.proc.pid for c in clients)
        assert not data["python"] and data["processes"] == len(clients) + data["console"]
        pids.update(observed)
        samples[cycle] = data

    with tempfile.TemporaryDirectory(dir=BUILD) as folder:
        async with Probe() as app, AsyncExitStack() as cleanup:
            env = isolated(Path(folder), app, True)
            queue = asyncio.Queue()
            app.received = Arrival(queue)

            async def call(client, label, tool, **args):
                app.received.clear()
                app.sent = None
                start = now()
                result = await client.call(tool, **args)
                end = now()
                mark(label, start, end)
                if label == "status":
                    assert not app.received and app.sent is None
                elif label == "first":
                    assert not app.received and app.sent
                    mark("first.to_hello", start, app.sent)
                    mark("first.return", app.sent, end)
                else:
                    assert app.received and app.sent
                    mark(label + ".to_app", start, app.received.first)
                    mark(label + ".exchange", app.received.first, app.sent)
                    mark(label + ".return", app.sent, end)
                return result

            total = 1 if single else 4
            for _ in range(total):
                wall = time_ns()
                launched = now()
                client = await launch(path, env, tools="handoff" if handoff else "drive")
                created = now()
                cleanup.push_async_callback(client.cleanup)
                clients.append(client)
                if handoff:
                    await client.init({})
                else:
                    await client.init({}, expected=TOOLS)
                if single:
                    initialized = now()
                    mark("launch", launched, initialized)
                    mark("launch.create", launched, created)
                    mark("launch.initialize", created, initialized)
                assert await call(client, "first", "task_status") == {"phase": "idle"}
            await until(lambda: app.clients == total)
            snapshot(0)
            if single:
                # Split process creation at the Windows FILETIME boundary. Do not
                # persist a PID or wall clock. Skip inconsistent clocks.
                birth = (pids[client.proc.pid] - 116444736000000000) * 100 - wall
                if 0 <= birth <= created - launched:
                    mark("launch.before_birth", 0, birth)
                    mark("launch.after_birth", launched + birth, created)
            for cycle in range(1, CYCLES + 1):
                if handoff:
                    started = await call(client, "start_task", "run_task", text=BEGIN["text"], mode="dry", wait=False)
                    assert started == dict(task=app.task, phase="working", steps=[])
                    assert app.received == [dict(type="run_task", text=BEGIN["text"], mode="dry")]
                else:
                    started = await call(client, "begin", "begin", goal=BEGIN["text"], mode="act")
                    assert started == dict(task=app.task, mode="act", phase="working")
                    assert app.received == [BEGIN]
                for case in (() if handoff else CASES):
                    prefs = dict(mcpEnabled=True, localDecisionModel=True, privateMode=False,
                                 decisionProvider="builtin" if case == "builtin" else "ollama",
                                 decisionModel="fixture", decisionVision=case == "vision")
                    (Path(folder) / "settings.json").write_text(json.dumps(prefs), encoding="utf8")
                    steps = VISUAL if case == "vision" else FIXED
                    async with asyncio.TaskGroup() as group:
                        group.create_task(respond(app, queue, SCRIPTS[case]))
                        result = await call(client, case, "run_plan", app="Display", steps=steps,
                                            request_id=f"{case}-{cycle}")
                    assert result["task"] == app.task and result["outcome"] == "verified"
                    assert result["complete"] is True and result["verified"] == result["total"] == len(steps)
                    assert len(app.received) == len(SCRIPTS[case]) and queue.empty()
                    if case == "vision":
                        assert [s["choice"] for s in result["steps"]] == CHOICES
                stopped = await call(client, "stop", "stop")
                assert stopped == dict(task=app.task, phase="stopped", steps=[])
                assert app.received == [dict(type="stop")]
                assert await call(client, "status", "task_status") == stopped
                if cycle % 8 == 0:
                    snapshot(cycle)

            while clients:
                child = clients.pop().proc
                start = now()
                child.stdin.close()
                assert await asyncio.wait_for(child.stdout.read(1), 10) == b""
                eof = now()
                assert await asyncio.wait_for(child.wait(), 10) == 0 and not await child.stderr.read()
                mark("close.to_eof", start, eof)
                mark("close.after_eof", eof, now())
                await until(lambda: app.clients == len(clients))
            await asyncio.sleep(.25)
            remaining, _ = sample(pids)
            assert remaining["processes"] == 0
    return dict(sha256=hashlib.sha256(path.read_bytes()).hexdigest(), tasks=CYCLES,
                timings_ms=quantiles(spans), after_stop=samples, remaining=remaining)


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("label", choices=("combined", "before", "after"))
    parser.add_argument("--handoff", action="store_true", help="profile detached dry tasks instead of Drive plans")
    parser.add_argument("--single-client", action="store_true", help="reuse a single executable for all tasks")
    args = parser.parse_args()
    BUILD.mkdir(exist_ok=True)
    report = await asyncio.wait_for(trial(args.exe.resolve(strict=True), args.handoff, single=args.single_client), 180)
    suite = "handoff-" if args.handoff else ""
    if args.single_client:
        suite = "single-" + suite
    (BUILD / f"session-{suite}{args.label}.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    print(args.label, report["tasks"], "tasks, remaining", report["remaining"]["processes"])
    for key, values in report["timings_ms"].items():
        print(key, values["median"], values["p95"])
    for cycle, row in report["after_stop"].items():
        print(cycle, row["private"], row["handles"], row["threads"])


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
