"""Measure Windows --mcp --tools drive against a scripted loopback app, without a driver."""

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
from bench_mcp_handoff import BUILD, FakeApp, isolated, launch, sample, timed, until

TOOLS = ("begin", "observe", "act", "run_plan", "finish", "task_status", "stop")
CYCLES = 8
TIMINGS = dict(start_ms=4, first_ms=4, status_ms=30, begin_ms=CYCLES, observe_ms=CYCLES,
               act_ms=CYCLES, run_plan_ms=CYCLES, finish_ms=CYCLES, stop_ms=CYCLES, close_ms=4)
ACT = "computer.click(at=(12, 34))"
READ = 'computer.app("Notes").read(view="tree", full=True)'
TREE = 'Window 0, App: "Notes"\nTree: full\n1 button One\n2 text Ready'
PLAN = dict(kind="click", title="Choose one", element=1, label="One",
            expect=dict(kind="tree_text", text="text One chosen"))
# Compare code as data only. The fake app never evaluates a command.
STEPS = (
    ("step", "computer.read()", TREE),
    ("step", ACT, "Clicked"),
    ("plan_step", READ, TREE),
    ("plan_step", 'print(computer.list_windows(app_name="Notes"))', "app=0 window=0 'Notes'"),
    ("plan_step", 'computer.app("Notes").element(1).click()', "Clicked"),
    ("plan_step", READ, TREE.replace("Ready", "One chosen")),
)
COMMANDS = (["begin", *(kind for kind, _, _ in STEPS), "finish", "begin", "stop"] * CYCLES
            + ["begin", "step"])


class Inbox(list):
    """Retain FakeApp's command log and wake the responder without a polling timer."""

    def __init__(self):
        super().__init__()
        self.queue = asyncio.Queue()

    def append(self, message):
        super().append(message)
        if message["type"] in ("step", "plan_step", "finish"):
            self.queue.put_nowait(message)


async def respond(app):
    for _ in range(CYCLES):
        for kind, code, text in STEPS:
            message = await app.received.queue.get()
            assert message["task"] == app.task and message["type"] == kind
            assert message["code"] == code and "request_id" not in message
            if kind == "plan_step":
                assert message["risky"] is False
            await app.answer_step(message["id"], content=[dict(type="text", text=text)])
        message = await app.received.queue.get()
        assert message == dict(type="finish", task=app.task, summary="Done")
        await app.done(message["summary"])


async def step(client, name, **arguments):
    # observe and act return content blocks, unlike the structured results of the other tools.
    result = await client.request("tools/call", name=name, arguments=arguments)
    assert not result.get("isError"), name
    status, block = result["content"]
    assert block == dict(type="text", text=TREE if name == "observe" else "Clicked")
    return json.loads(status["text"])


async def trial(exe, native, *, pacer=None):
    row = dict(idle={}, **{key: [] for key in TIMINGS})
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
            app.received = Inbox()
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
            for _ in range(TIMINGS["status_ms"]):
                assert await timed(row["status_ms"], client.call, "task_status") == {"phase": "idle"}
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(respond(app))
                for cycle in range(CYCLES):
                    started = await timed(row["begin_ms"], client.call, "begin", goal="ทดสอบ", mode="act")
                    assert started == dict(task=app.task, mode="act", phase="working")
                    expected = dict(task=app.task, outcome="ran", phase="working")
                    assert await timed(row["observe_ms"], step, client, "observe") == expected
                    assert await timed(row["act_ms"], step, client, "act", title="Click",
                                       code=ACT, request_id="click-1") == expected
                    plan = await timed(row["run_plan_ms"], client.call, "run_plan", app="Notes",
                                       steps=[PLAN], request_id="plan-1")
                    assert plan["task"] == app.task and plan["complete"] and plan["verified"] == 1
                    assert plan["outcome"] == "verified"
                    if cycle == CYCLES - 1:
                        assert app.busy
                        row["active"] = snapshot()
                    done = await timed(row["finish_ms"], client.call, "finish", summary="Done")
                    assert done == dict(task=app.task, steps=[], summary="Done", outcome="done")
                    # Separate task so stop always measures a real state transition.
                    await client.call("begin", goal="Stop test", mode="dry")
                    stopped = await timed(row["stop_ms"], client.call, "stop")
                    assert stopped == dict(task=app.task, phase="stopped", steps=[])
            assert not app.busy
            row["after_stop"] = snapshot()
            # Leave one observe unanswered and close its owner first. No replay is allowed.
            await client.call("begin", goal="Pending", mode="dry")
            await client.send(id="pending", method="tools/call", params=dict(name="observe", arguments={}))
            pending = await asyncio.wait_for(app.received.queue.get(), 10)
            assert pending["task"] == app.task and pending["code"] == "computer.read()"
            row["pending"] = snapshot()
            while clients:
                await timed(row["close_ms"], clients.pop().close)
                await until(lambda: app.clients == len(clients))
            await asyncio.sleep(.25)
            row["leftover"], _ = sample(all_pids)
            assert not row["leftover"]["processes"]
            assert [message["type"] for message in app.received] == COMMANDS
            row["commands"] = len(app.received)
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
        print(label, i + 1, "start ms", median(row["start_ms"]), "4 private MiB",
              round(row["idle"][4]["private"] / 2**20, 2), "remaining", row["leftover"]["processes"], flush=True)
    (BUILD / f"mcp-drive-{label}.json").write_text(json.dumps(data, indent=2), encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
