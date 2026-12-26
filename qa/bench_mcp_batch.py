"""Compare historical, test-only FastMCP Drive calls for four checked clicks on a scripted display.

Run with the bridge's Python. FastMCP runs in process, FakeApp on loopback and
Session with a fake driver. No real input, model service, settings or keys.
Exclude setup, begin and the initial observe common to all paths.
The external check is a mock socket reply with no inference or HTTP latency.
"""

import asyncio
import base64
import json
from pathlib import Path
from statistics import median
import sys
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from tests.mcp_reference.app_link import AppLink, Endpoint
from tests.mcp_reference.decision_model import DecisionChoice
from openskydive_bridge.driver import Driving
from tests.mcp_reference.mcp_server import build_server, tool_sets
from openskydive_bridge.protocol import Event, StepAnswer
from openskydive_bridge.redact import Redactor
from tests.mcp_reference.remote_control import RemoteControl, for_caller
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.session import Session
from tests.fake_app import FakeApp
from tests.test_driving import Desk, NoModel, command
from tests.test_window_frames import png

METHODS = ("act+observe", "run_plan", "plan+local", "plan+mock", "plan+vision")
LABELS = ("One", "Two", "Three", "Four")
CLICKS = [f'computer.app("Display").element({i}).click()' for i in range(1, 5)]
FIXED = [
    {"kind": "click", "element": i, "label": label, "title": f"Choose {label}",
     "expect": {"kind": "tree_text", "text": "text " + "1234"[:i]}}
    for i, label in enumerate(LABELS, 1)
]
WINDOWS = 'print(computer.list_windows(app_name="Display"))'
IMAGE = 'computer.app("Display").read(view="image")'
PICTURE = base64.b64encode(png()).decode()
# Alternate the positions of the intended and decoy actions. The model is a scripted
# fixture, so this measures transport and verification only, never visual accuracy.
VISUAL = [
    {"kind": "choose", "goal": "Select the matching button", "options": [
        {"when": "The sample is dark", "action": action},
        {"when": "The sample is light", "action": FIXED[(i + 1) % 4]},
    ][::(1 if i % 2 == 0 else -1)]}
    for i, action in enumerate(FIXED)
]
TREES = {'computer.app("Display").read(view="tree", full=True)',
         "computer.app('Display').read()", "computer.app('Display').read(full=True)"}


class Display(Desk):
    value = ""

    async def call(self, title, code):
        # Only inspect the request string. Nothing received over the socket is executed.
        self.calls.append(code)
        if code == IMAGE:
            caption = ('Image 1.1\nImage: window 300x200 px\nWindow 0: "Example", App: Display\n'
                       'Window state (independent samples during capture): onScreen=true; ownerForeground=true.')
            return {"content": [{"type": "text", "text": caption},
                                {"type": "image", "mimeType": "image/png", "data": PICTURE}], "isError": False}
        if code in TREES:
            buttons = "".join(f"{i} button {label}\n" for i, label in enumerate(LABELS, 1))
            status = "Ready" if len(self.value) % 2 else "พร้อม"
            text = f'Window 0, App: "Display"\nTree: full\n{buttons}5 text {self.value or "0"}\n6 status {status}'
        elif code == WINDOWS:
            text = "app=0 window=0 'Display'"
        else:
            assert code == CLICKS[len(self.value)]
            if not (self.scenario == "stuck" and code == CLICKS[1]):
                self.value += str(len(self.value) + 1)
            text = "ok"
        return {"content": [{"type": "text", "text": text}], "isError": False}


class Inbox(list):
    """Keep FakeApp's receive log and forward steps immediately without polling."""

    def __init__(self, queue):
        super().__init__()
        self.queue = queue

    def append(self, message):
        super().append(message)
        if message["type"] in ("step", "plan_step", "decision_check", "vision_check"):
            self.queue.put_nowait(message)


async def relay(queue, app, session, questions, scenario):
    while True:
        message = await queue.get()
        if isinstance(message, StepAnswer):
            await app.answer_step(message.id, message.outcome, message.content, message.is_error, message.note)
        elif isinstance(message, Event):
            await app.emit(message.type, **message.fields)
            if message.type == "confirm":
                questions.append(message.fields["step_id"])
                allow = not (scenario == "skip" and len(questions) == 2)
                await session.handle(command("answer", task=app.task, id=message.fields["id"], allow=allow))
        elif message["type"] == "vision_check":
            assert message["step"] == app.steps()[-1][0] and app.steps()[-1][-1] == IMAGE
            assert all(set(option) == {"kind", "when"} for option in message["options"])
            which = next(i for i, item in enumerate(message["options"], 1) if item["when"] == "The sample is dark")
            await app.raw(json.dumps({"type": "vision_result", "id": message["id"], "task": app.task, "choice": which}))
        elif message["type"] == "decision_check":
            assert message["labels"] in (["Ready"], ["พร้อม"])
            assert message["step"] == app.steps()[-1][0] and message["task"] == app.task
            await app.raw(json.dumps({"type": "decision_result", "id": message["id"],
                                      "task": app.task, "state": "ready"}))
        else:
            assert message["task"] == app.task
            fields = {k: message[k] for k in ("id", "task", "title", "code", "risky") if k in message}
            await session.handle(command("step", **fields))


async def run(method, scenario="ok"):
    steps = VISUAL if method == "plan+vision" else FIXED
    queue, desk, questions = asyncio.Queue(), Display(), []
    desk.scenario = scenario
    async with FakeApp() as app:
        app.received = Inbox(queue)
        remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, app.token)),
                               scrub=for_caller(Redactor.from_env({})))
        provider = (lambda: DecisionChoice("ollama", "fixture")) if method == "plan+mock" else None
        if method == "plan+vision":
            provider = lambda: DecisionChoice("ollama", "fixture", vision=True)
        server = build_server(remote, tool_sets("drive"), local_checks=lambda: method == "plan+local",
                              decision_provider=provider)
        session = Session(NoModel(), queue.put_nowait, confirm_all=True, scope=EveryApp(),
                          driving=Driving(desk, queue.put_nowait))
        calls = 0

        async def call(name, **args):
            nonlocal calls
            calls += 1
            result = await server.call_tool(name, args)
            blocks = result[0] if isinstance(result, tuple) else result
            return json.loads(blocks[0].text), [block.text for block in blocks[1:]]

        try:
            async with asyncio.timeout(12), asyncio.TaskGroup() as tasks:
                worker = tasks.create_task(relay(queue, app, session, questions, scenario))
                await call("begin", goal="Choose four buttons")
                await session.handle(command("drive", task=app.task, text="Choose four buttons", mode="act"))
                status, text = await call("observe", app="Display")
                assert status["outcome"] == "ran" and "5 text 0" in text[0]
                start = len(app.steps())
                calls = verified = 0
                desk.calls.clear()
                t0 = perf_counter()
                if method == "act+observe":
                    for i, (step, code) in enumerate(zip(steps, CLICKS), 1):
                        status, _ = await call("act", title=step["title"], code=code, request_id=f"click-{i}")
                        if status["outcome"] == "not_run":
                            assert scenario == "skip"
                            break
                        assert status["outcome"] == "ran"
                        status, text = await call("observe", app="Display")
                        assert status["outcome"] == "ran"
                        if "5 " + step["expect"]["text"] not in text[0].splitlines():
                            break
                        verified += 1
                else:
                    result, _ = await call("run_plan", app="Display", steps=steps, request_id="plan-1")
                    verified = result["verified"]
                    assert result["complete"] is (scenario == "ok")
                    if scenario == "ok":
                        assert result["outcome"] == "verified"
                        if method == "plan+vision":
                            assert [r["choice"] for r in result["steps"]] == [
                                next(n for n, option in enumerate(step["options"], 1)
                                     if option["when"] == "The sample is dark") for step in steps
                            ]
                        local = method in ("plan+local", "plan+vision")
                        assert all(r.get("local_status") == ("ready" if local else None) for r in result["steps"])
                    else:
                        assert result["steps"][-1]["result"] == ("refused" if scenario == "skip" else "check failed")
                elapsed = (perf_counter() - t0) * 1000
                worker.cancel()
                sent = app.steps()[start:]
                attempted = [(sid, code) for sid, _, code in sent if code in CLICKS]
                assert [sid for sid, _ in attempted] == questions
                assert [code for _, code in attempted] == (CLICKS if scenario == "ok" else CLICKS[:2])
                inputs = [code for code in desk.calls if code in CLICKS]
                assert inputs == CLICKS[:{"ok": 4, "skip": 1, "stuck": 2}[scenario]]
                assert desk.value == ("1234" if scenario == "ok" else "1")
                assert verified == len(desk.value) and not NoModel.called
                decisions = sum(m["type"] == "decision_check" for m in app.received)
                assert decisions == (len(desk.value) if method == "plan+mock" else 0)
                if method == "plan+vision":
                    decisions = sum(m["type"] == "vision_check" for m in app.received)
                    assert decisions == len(attempted) and desk.calls.count(IMAGE) == 2 * decisions
                if scenario == "ok":
                    order = ["read" if code in TREES else code for code in desk.calls if code != WINDOWS]
                    initial = [] if method == "act+observe" else ["read"]
                    checks = ["read", "read"] if method == "plan+mock" else ["read"]
                    pre = [IMAGE, IMAGE, "read"] if method == "plan+vision" else []
                    assert order == initial + [item for click in CLICKS for item in (*pre, click, *checks)]
                reads = sum(code in TREES for code in desk.calls)
                return (calls, len(sent), reads, desk.calls.count(WINDOWS), len(inputs), len(questions), decisions), elapsed
        finally:
            await session.close()
            await remote.close()


async def main():
    for method in METHODS:
        for scenario in ("skip", "stuck"):
            await run(method, scenario)
    print("All methods stop on a declined click or unmet check. No later input sent.")
    counts = {method: (await run(method))[0] for method in METHODS}  # warm up
    samples = {method: [] for method in METHODS}
    for i in range(21):
        order = i % len(METHODS)
        for method in METHODS[order:] + METHODS[:order]:
            totals, elapsed = await run(method)
            assert totals == counts[method]
            samples[method].append(elapsed)
    print("FastMCP in process + loopback + fake desktop, 21 warm samples, no model or human delays")
    headings = ("tool_calls", "socket_steps", "tree_reads", "list_windows", "clicks", "prompts", "mock_calls")
    print(f"{'Method':<12}", *headings, "median_ms")
    for method in METHODS:
        row = [str(n).rjust(len(label)) for n, label in zip(counts[method], headings)]
        print(f"{method:<12}", *row, f"{median(samples[method]):9.3f}")


if __name__ == "__main__":
    asyncio.run(main())
