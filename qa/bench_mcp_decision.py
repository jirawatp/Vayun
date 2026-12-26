"""Time checked Drive plans against FakeApp on Windows. No desktop, model or HTTP calls."""

import argparse
import asyncio
from contextlib import AsyncExitStack
import hashlib
import json
from pathlib import Path
from statistics import median
import sys
import tempfile
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_drive import TOOLS
from bench_mcp_handoff import BUILD, FakeApp, isolated, launch, sample, timed, until
from bench_mcp_batch import CLICKS, FIXED, IMAGE, Inbox, LABELS, PICTURE, VISUAL, WINDOWS

CASES = ("builtin", "external", "vision")
CYCLES = 8
TIMINGS = dict(start_ms=4, first_ms=4, begin_ms=CYCLES, stop_ms=CYCLES, close_ms=4,
               **{case + "_ms": CYCLES for case in CASES})
READ = 'computer.app("Display").read(view="tree", full=True)'
CAPTION = ('Image 1.1\nImage: window 300x200 px\nWindow 0: "Example", App: Display\n'
           'Window state (independent samples during capture): onScreen=true; ownerForeground=true.')
FRAME = [dict(type="text", text=CAPTION), dict(type="image", mimeType="image/png", data=PICTURE)]
CHOICES = [1, 2, 1, 2]
BEGIN = dict(type="begin", text="ทดสอบ", mode="act")


def tree(n):
    buttons = "".join(f"{i} button {label}\n" for i, label in enumerate(LABELS, 1))
    status = "Ready" if n % 2 else "พร้อม"
    return f'Window 0, App: "Display"\nTree: full\n{buttons}5 text {"1234"[:n] or "0"}\n6 status {status}'


def step(code, reply, title="Check the app window"):
    return (dict(type="plan_step", title=title, code=code, risky=False),
            [dict(type="text", text=reply)] if isinstance(reply, str) else reply)


def script(case):
    """Exact allowed commands in order. Code is only compared as text."""
    yield step(READ, tree(0))
    yield step(WINDOWS, "app=0 window=0 'Display'")
    for i, click in enumerate(CLICKS):
        if case == "vision":
            capture = step(IMAGE, FRAME, "Check the app window for a visual choice")
            yield capture
            options = [dict(kind="click", when=o["when"]) for o in VISUAL[i]["options"]]
            yield dict(type="vision_check", options=options, goal=VISUAL[i]["goal"]), dict(
                type="vision_result", choice=CHOICES[i])
            yield capture
            yield step(READ, tree(i))
        yield step(click, "ok", FIXED[i]["title"])
        yield step(READ, tree(i + 1))
        if case == "external":
            yield dict(type="decision_check", labels=["Ready" if i % 2 == 0 else "พร้อม"]), dict(
                type="decision_result", state="ready")
            yield step(READ, tree(i + 1))


SCRIPTS = {case: list(script(case)) for case in CASES}
PENDING = SCRIPTS["vision"][:4]  # Disconnect during the first visual choice, before any input.
COMMANDS = ([BEGIN, *(msg for case in CASES for msg, _ in SCRIPTS[case]), dict(type="stop")] * CYCLES
            + [BEGIN, *(msg for msg, _ in PENDING)])


def fingerprint(messages):
    normalized = [{k: v for k, v in msg.items() if k not in ("task", "id", "step")} for msg in messages]
    return hashlib.sha256(json.dumps(normalized, sort_keys=True).encode()).hexdigest()


async def respond(app, queue, entries, *, pending=False):
    previous = None
    for index, (expected, reply) in enumerate(entries):
        msg = await queue.get()
        fields = dict(expected, task=app.task, id=msg["id"])
        if msg["type"] == "plan_step":
            assert msg == fields
            previous = msg["id"]
            await app.answer_step(previous, content=reply)
        else:
            assert msg == dict(fields, step=previous)
            if pending and index == len(entries) - 1:
                return
            await app.raw(json.dumps(dict(reply, id=msg["id"], task=app.task)))


async def trial(exe, native, *, pacer=None):
    row = dict(idle={}, choices=[], **{key: [] for key in TIMINGS})
    clients, all_pids = [], {}

    def snapshot():
        data, pids = sample(c.proc.pid for c in clients)
        assert data["python"] == (0 if native else len(clients)), data
        assert len(pids) == len(clients) + data["python"] + data["console"], data
        all_pids.update(pids)
        return data

    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        async with FakeApp() as app, AsyncExitStack() as cleanup:
            env = isolated(Path(tmp), app, native)
            settings = Path(tmp) / "settings.json"
            queue = asyncio.Queue()
            app.received = Inbox(queue)
            for n in range(1, 5):
                if pacer is not None:
                    await pacer.wait()
                started = perf_counter()
                client = await launch(exe, env, tools="drive")
                cleanup.push_async_callback(client.cleanup)
                clients.append(client)
                await client.init({}, expected=TOOLS)
                row["start_ms"].append(round((perf_counter() - started) * 1000, 4))
                if pacer is not None:
                    pacer.started()
                assert app.clients == n - 1
                assert await timed(row["first_ms"], client.call, "task_status") == {"phase": "idle"}
                await until(lambda: app.clients == n)
                if n in (1, 2, 4):
                    await asyncio.sleep(.25)
                    row["idle"][n] = snapshot()
            for cycle in range(CYCLES):
                started = await timed(row["begin_ms"], client.call, "begin", goal=BEGIN["text"], mode="act")
                assert started == dict(task=app.task, mode="act", phase="working")
                for case in CASES:
                    # Only saved preferences can enable a model. Exclude the fixture write from plan latency.
                    prefs = dict(mcpEnabled=True, localDecisionModel=True, privateMode=False,
                                 decisionProvider="builtin" if case == "builtin" else "ollama",
                                 decisionModel="fixture", decisionVision=case == "vision")
                    settings.write_text(json.dumps(prefs), encoding="utf8")
                    steps = VISUAL if case == "vision" else FIXED
                    async with asyncio.TaskGroup() as tasks:
                        tasks.create_task(respond(app, queue, SCRIPTS[case]))
                        result = await timed(row[case + "_ms"], client.call, "run_plan", app="Display",
                                             steps=steps, request_id=f"{case}-{cycle}")
                        assert result["task"] == app.task and result["outcome"] == "verified", case
                        assert result["complete"] is True and result["verified"] == result["total"] == len(steps)
                    status = "decision_status" if case == "external" else "local_status"
                    records = [dict(kind="click", result="ok", **{status: "ready"}) for _ in steps]
                    if case == "vision":
                        for record, choice in zip(records, CHOICES, strict=True):
                            record["choice"] = choice
                        row["choices"].append([r["choice"] for r in result["steps"]])
                    assert result["steps"] == records, case
                    if cycle == CYCLES - 1:
                        assert app.busy
                        row[case] = snapshot()
                stopped = await timed(row["stop_ms"], client.call, "stop")
                assert stopped == dict(task=app.task, phase="stopped", steps=[])
            assert not app.busy
            row["after_stop"] = snapshot()
            await client.call("begin", goal=BEGIN["text"], mode="act")
            await client.send(id="pending", method="tools/call", params=dict(
                name="run_plan", arguments=dict(app="Display", steps=VISUAL, request_id="pending")))
            await asyncio.wait_for(respond(app, queue, PENDING, pending=True), 10)
            row["pending"] = snapshot()
            while clients:
                await timed(row["close_ms"], clients.pop().close)
                await until(lambda: app.clients == len(clients))
            await asyncio.sleep(.25)
            row["leftover"], _ = sample(all_pids)
            assert not row["leftover"]["processes"] and len(app.first_lines) == 4
            ids = [msg["id"] for msg in app.received if "id" in msg]
            assert queue.empty() and len(set(ids)) == len(ids)
            row["commands"] = len(app.received)
            row["fingerprint"] = fingerprint(app.received)
            assert row["commands"] == len(COMMANDS) and row["fingerprint"] == fingerprint(COMMANDS)
    return row


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--rounds", type=int, default=5, choices=range(1, 11))
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    label = "rust" if args.native else "python"
    data = dict(sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), size=exe.stat().st_size, rows=[])
    BUILD.mkdir(exist_ok=True)
    for i in range(args.rounds):
        row = await asyncio.wait_for(trial(exe, args.native), 100)
        data["rows"].append(row)
        print(label, i + 1, "plan median ms", {case: median(row[case + "_ms"]) for case in CASES},
              "commands", row["commands"], "remaining", row["leftover"]["processes"], flush=True)
    (BUILD / f"mcp-decision-{label}.json").write_text(json.dumps(data, indent=2), encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
