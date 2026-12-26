"""Offline Windows phase measurements for first status and detached Handoff.

Run under the Windows job guard. Keep clients open while reconnecting to a
synthetic app. These are not fresh-process samples for the release gate.
"""
import argparse
import asyncio
from collections import defaultdict
from contextlib import AsyncExitStack
from hashlib import sha256
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from typing import NamedTuple
from time import perf_counter_ns as now

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_drive import TOOLS
from bench_mcp_handoff import BUILD, FakeApp, isolated, launch, sample, until
from profile_mcp_session import quantiles

START_GAP = 30
ROUNDS = 24


class Arrivals(list):
    def append(self, message):
        self.at = now()
        super().append(message)


class Trace(FakeApp):
    def __init__(self):
        super().__init__()
        self.first_lines = Arrivals()
        self.received = Arrivals()

    async def _serve(self, reader, writer):
        self.accepted = now()
        await super()._serve(reader, writer)

    async def _tell(self, writer, text):
        self.sent = now()
        await super()._tell(writer, text)


class Pacer:
    def __init__(self):
        self.ready = 0

    async def wait(self):
        delay = self.ready - now()
        if delay > 0:
            await asyncio.sleep(delay / 1e9)

    def started(self):
        # Start the gap after initialization, so a slow launch cannot consume it.
        self.ready = now() + START_GAP * 1_000_000_000


class Group(NamedTuple):
    app: Trace
    clients: list
    spans: dict
    resources: dict


def record(spans, name, start, *points):
    left = start
    for label, right in points:
        assert left <= right
        spans[name + "." + label].append(round((right - left) / 1e6, 6))
        left = right
    spans[name].append(round((left - start) / 1e6, 6))


async def connect(group, client, label):
    app = group.app
    count = len(app.first_lines)
    active = app.clients
    start = now()
    result = await client.call("task_status")
    end = now()
    assert result == {"phase": "idle"} and not app.received
    await until(lambda: app.clients == active + 1)
    assert len(app.first_lines) == count + 1
    record(group.spans, label, start, ("accept", app.accepted), ("login", app.first_lines.at),
           ("hello", app.sent), ("return", end))


async def reconnect(group):
    await group.app.drop_clients()
    # Allow the peer FIN to reach the waiting reader before the next request.
    # Never retry an early status reply. The login counter must advance exactly once.
    await asyncio.sleep(.05)
    for client in group.clients:
        await connect(group, client, "reconnect")


async def handoff(group, batch):
    app = group.app
    client = group.clients[batch % len(group.clients)]
    await asyncio.sleep(.25)
    for _ in range(30):
        status = await client.call("task_status")
        assert status["phase"] == ("stopped" if batch else "idle")
    for cycle in range(8):
        start = now()
        result = await client.call("run_task", text="ทดสอบ", mode="dry", wait=False)
        end = now()
        assert result == dict(task=app.task, phase="working", steps=[])
        assert app.received[-1] == dict(type="run_task", text="ทดสอบ", mode="dry")
        record(group.spans, "start", start, ("call", app.received.at),
               ("exchange", app.sent), ("return", end))
        group.spans["next" if cycle else "first_in_batch"].append(group.spans["start"][-1])
        assert await client.call("stop") == dict(task=app.task, phase="stopped", steps=[])
    assert [r["type"] for r in app.received] == ["run_task", "stop"] * 8
    app.received.clear()


def snapshot(group, label):
    counters, pids = sample(c.proc.pid for c in group.clients)
    assert counters["processes"] == len(group.clients) and not counters["python"]
    group.resources[label] = counters
    return pids


def order(sides, index):
    return list(reversed(sides)) if index % 2 else list(sides)


async def compare(paths, suite, pacer, reports):
    count = 1 if suite == "drive" else 4
    async with AsyncExitStack() as stack:
        groups, environments, identities = {}, {}, {}
        for side in paths:
            tmp = stack.enter_context(TemporaryDirectory(dir=BUILD))
            app = await stack.enter_async_context(Trace())
            groups[side] = Group(app, [], defaultdict(list), {})
            environments[side] = isolated(Path(tmp), app, True)
        for index in range(count):
            for side in order(paths, index):
                group = groups[side]
                await pacer.wait()
                start = now()
                client = await launch(paths[side], environments[side], tools=suite)
                created = now()
                stack.push_async_callback(client.cleanup)
                group.clients.append(client)
                await client.init({}, **({"expected": TOOLS} if suite == "drive" else {}))
                record(group.spans, "startup", start, ("spawn", created), ("discover", now()))
                pacer.started()
                assert group.app.clients == index and len(group.app.first_lines) == index
                await connect(group, client, "first")
                print(suite, side, "initialized", index + 1, "of", count, flush=True)
        for side, group in groups.items():
            identities[side] = snapshot(group, "initial")
        for index in range(ROUNDS * 4 // count):
            for side in order(paths, index):
                await reconnect(groups[side])
        for group in groups.values():
            assert len(group.app.first_lines) == count + ROUNDS * 4
            snapshot(group, "connected")
        if suite == "handoff":
            for batch in range(ROUNDS):
                for side in order(paths, batch):
                    await handoff(groups[side], batch)
                    if (batch + 1) % 8 == 0:
                        snapshot(groups[side], str((batch + 1) * 8))
        for side, group in groups.items():
            for client in reversed(group.clients):
                start = now()
                await client.close()
                group.spans["close"].append(round((now() - start) / 1e6, 6))
            await until(lambda: group.app.clients == 0)
            await asyncio.sleep(.25)
            remaining, _ = sample(identities[side])
            assert not any(remaining.values())
            reports[side][suite] = dict(timings_ms=quantiles(group.spans), samples_ms=group.spans,
                                        resources=group.resources, remaining=remaining)


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prior", type=Path)
    parser.add_argument("candidate", type=Path)
    paths = {side: path.resolve(strict=True) for side, path in vars(parser.parse_args()).items()}
    reports = {side: dict(sha256=sha256(path.read_bytes()).hexdigest()) for side, path in paths.items()}
    if reports["prior"]["sha256"] == reports["candidate"]["sha256"]:
        parser.error("Provide distinct native builds.")
    BUILD.mkdir(exist_ok=True)
    pacer = Pacer()
    for suite in ("drive", "handoff"):
        await compare(paths, suite, pacer, reports)
        for side in paths:
            for key, values in reports[side][suite]["timings_ms"].items():
                print(suite, side, key, values["n"], values["median"], values["p95"], flush=True)
    for side, path in paths.items():
        assert reports[side]["sha256"] == sha256(path.read_bytes()).hexdigest()
    report = dict(minimum_gap_s=START_GAP, rounds=ROUNDS, **reports)
    (BUILD / "mcp-calls.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
