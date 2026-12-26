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
        self.gaps_ns = []

    async def wait(self):
        current = now()
        while current < self.ready:
            await asyncio.sleep((self.ready - current) / 1e9)
            current = now()
        if self.ready:
            self.gaps_ns.append(current - self.ready + START_GAP * 1_000_000_000)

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


async def warm_status(group, batch, phase):
    client = group.clients[batch % len(group.clients)]
    await asyncio.sleep(.25)
    for _ in range(30):
        started = now()
        status = await client.call("task_status")
        group.spans["warm_status"].append(round((now() - started) / 1e6, 6))
        assert status["phase"] == phase


async def handoff(group, batch):
    app = group.app
    client = group.clients[batch % len(group.clients)]
    await warm_status(group, batch, "stopped" if batch else "idle")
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


PHASES = set("""INIT WAKE ENDPOINT_OPEN ENDPOINT_READ ENDPOINT_JSON SOCKET TCP LOGIN HELLO
                HELLO_JSON OPEN_TOTAL CLIENT_JSON APP_JSON PROGRESS SEND_TASK WAIT_ACCEPT STATUS READY""".split())


def decode_profile(data):
    """Only fixed phase names, counts and bounded integer durations may enter the archive."""
    try:
        raw = json.loads(data)
        if not isinstance(raw, list) or len(raw) != len(PHASES):
            raise ValueError
        records = {}
        for key, (count, samples) in raw:
            if (key not in PHASES or key in records or type(count) is not int or count < 0
                    or not isinstance(samples, list) or len(samples) != min(256, count)
                    or any(type(t) is not int or not 0 <= t < 2**64 for t in samples)):
                raise ValueError
            records[key] = dict(count=count, ns=samples)
        return records
    except (TypeError, ValueError):
        raise ValueError("Missing or invalid MCP timing record") from None


async def close_profiled(client):
    # Drain the bounded diagnostic stream while the process exits. Do not
    # include JSON decoding and aggregation in the shutdown measurement.
    proc = client.proc
    proc.stdin.close()
    diagnostics, code = await asyncio.wait_for(asyncio.gather(proc.stderr.read(), proc.wait()), 10)
    if code or await proc.stdout.read(1):
        raise ValueError("Unexpected exit from profiled launcher")
    return diagnostics


async def compare(paths, suite, pacer, reports, instrumented=False):
    count = 1 if suite == "drive" else 4
    async with AsyncExitStack() as stack:
        groups, environments, identities = {}, {}, {}
        for side in paths:
            tmp = stack.enter_context(TemporaryDirectory(dir=BUILD))
            app = await stack.enter_async_context(Trace())
            groups[side] = Group(app, [], defaultdict(list), {})
            environments[side] = isolated(Path(tmp), app, True)
            if instrumented:
                environments[side]["VAYUN_MCP_PROFILE"] = "1"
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
                group.spans["startup_and_first"].append(round(
                    group.spans["startup"][-1] + group.spans["first"][-1], 6))
                print(suite, side, "initialized", index + 1, "of", count, flush=True)
        for side, group in groups.items():
            identities[side] = snapshot(group, "initial")
        for index in range(ROUNDS * 4 // count):
            for side in order(paths, index):
                await reconnect(groups[side])
        for group in groups.values():
            assert len(group.app.first_lines) == count + ROUNDS * 4
            snapshot(group, "connected")
        for batch in range(ROUNDS):
            for side in order(paths, batch):
                if suite == "handoff":
                    await handoff(groups[side], batch)
                else:
                    await warm_status(groups[side], batch, "idle")
                if (batch + 1) % 8 == 0:
                    snapshot(groups[side], f"batch_{batch + 1}")
        for side, group in groups.items():
            profiles = []
            for client in reversed(group.clients):
                start = now()
                if instrumented:
                    diagnostics = await close_profiled(client)
                else:
                    await client.close()
                group.spans["close"].append(round((now() - start) / 1e6, 6))
                if instrumented:
                    profiles.append(decode_profile(diagnostics))
            await until(lambda: group.app.clients == 0)
            await asyncio.sleep(.25)
            remaining, _ = sample(identities[side])
            assert not any(remaining.values())
            reports[side][suite] = dict(timings_ms=quantiles(group.spans), samples_ms=group.spans,
                                        resources=group.resources, remaining=remaining)
            if instrumented:
                for profile in profiles:
                    for key in ("WAKE", "ENDPOINT_OPEN", "ENDPOINT_READ", "ENDPOINT_JSON", "SOCKET", "TCP",
                                "LOGIN", "HELLO", "HELLO_JSON", "OPEN_TOTAL", "READY"):
                        if profile[key]["count"] != 1 + ROUNDS * 4 // count:
                            raise ValueError(f"Incomplete {key} samples")
                    for key in ("SEND_TASK", "WAIT_ACCEPT"):
                        if profile[key]["count"] != (ROUNDS * 8 // count if suite == "handoff" else 0):
                            raise ValueError(f"Incomplete {key} samples")
                reports[side][suite]["rust"] = list(reversed(profiles))


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prior", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--instrumented", action="store_true", help="Require Rust profiler builds on both sides")
    args = parser.parse_args()
    paths = {side: getattr(args, side).resolve(strict=True) for side in ("prior", "candidate")}
    reports = {side: dict(sha256=sha256(path.read_bytes()).hexdigest()) for side, path in paths.items()}
    if reports["prior"]["sha256"] == reports["candidate"]["sha256"]:
        parser.error("Provide distinct native builds.")
    BUILD.mkdir(exist_ok=True)
    pacer = Pacer()
    for suite in ("drive", "handoff"):
        await compare(paths, suite, pacer, reports, args.instrumented)
        for side in paths:
            for key, values in reports[side][suite]["timings_ms"].items():
                print(suite, side, key, values["n"], values["median"], values["p95"], flush=True)
    for side, path in paths.items():
        assert reports[side]["sha256"] == sha256(path.read_bytes()).hexdigest()
    assert len(pacer.gaps_ns) == 9 and min(pacer.gaps_ns) >= START_GAP * 1_000_000_000
    report = dict(minimum_gap_s=START_GAP, gaps_ns=pacer.gaps_ns, rounds=ROUNDS, **reports)
    output = "mcp-instrumented.json" if args.instrumented else "mcp-calls.json"
    (BUILD / output).write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
