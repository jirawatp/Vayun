"""The jiuwen agent: the default, assembled without history rewrites, gated and stoppable."""

import asyncio
import time

import pytest

from openskydive_bridge import __main__ as bridge_main
from openskydive_bridge.jiuwen_agent import STEERED_NOTE, JiuwenAgent, area_possible, chosen, driver_env, with_driver_env
from openskydive_bridge.protocol import Command
from openskydive_bridge.real_agent import RealAgent, screen
from openskydive_bridge.restart import OPENING_LIST
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.session import Session

from .jiuwen_stand_ins import Connection, ScriptedModel, text_reply, tool_reply
from .driver_delivery import Delivery
from .driver_fixtures import CALC_KEYS, calculator

STOP_WITHIN = 1.0


def _args(argv=()):
    return bridge_main._arguments(list(argv))


def test_the_jiuwen_agent_is_the_default_and_classic_runs_the_previous_one(monkeypatch):
    monkeypatch.delenv("VAYUN_AGENT", raising=False)
    assert type(bridge_main._agent(_args(), None)) is JiuwenAgent
    for default in ("", " ", "default", "Default", "jiuwen"):
        monkeypatch.setenv("VAYUN_AGENT", default)
        assert type(bridge_main._agent(_args(), None)) is JiuwenAgent
    for classic in ("classic", " Classic "):
        monkeypatch.setenv("VAYUN_AGENT", classic)
        assert type(bridge_main._agent(_args(), None)) is RealAgent
    for unknown in ("fast", "jiuwenx", "classicx"):
        # A misspelt choice runs no agent, and each task fails with why (test_a_misspelt_agent_fails_each_task_...).
        monkeypatch.setenv("VAYUN_AGENT", unknown)
        refused = bridge_main._agent(_args(), None)
        assert type(refused) is bridge_main.Refused
        assert refused.reason.startswith(f"VAYUN_AGENT='{unknown}' is not an agent")
    monkeypatch.setenv("VAYUN_AGENT", " Jiuwen ")
    assert type(bridge_main._agent(_args(), None)) is JiuwenAgent
    assert chosen({"VAYUN_AGENT": "jiuwen"}) and chosen({}) and not chosen({"VAYUN_AGENT": "classic"})


async def test_a_misspelt_agent_fails_each_task_with_why_and_the_bridge_stays_up(monkeypatch):
    """(review of #160, F2) The bridge used to exit, and the app showed only "The agent stopped unexpectedly".
    Through the real Session each task now fails with the variable's own message, and nothing ran."""
    from .test_session import Overlay

    monkeypatch.setenv("VAYUN_AGENT", "jiuwn")
    overlay = Overlay(bridge_main._agent(_args(), None), confirm=False)
    try:
        for task in ("t1", "t2"):
            await overlay.start(task=task)
            await overlay.until("failed", count=1 if task == "t1" else 2)
        failures = overlay.of("failed")
        assert [f.fields["task"] for f in failures] == ["t1", "t2"]
        for failure in failures:
            assert failure.fields["reason"].startswith("VAYUN_AGENT='jiuwn' is not an agent: set it to 'classic'")
            assert failure.fields["detail"] == "nothing changed"
    finally:
        await overlay.session.close()


def test_the_demo_ignores_the_choice(monkeypatch):
    monkeypatch.setenv("VAYUN_AGENT", "jiuwen")
    assert type(bridge_main._agent(_args(argv=["--fake"]), None)).__name__ == "FakeAgent"


@pytest.fixture
def needs_computer_use():
    pytest.importorskip("computer_use_agent")
    pytest.importorskip("mcp")


async def test_qwen_desktop_task_needs_only_dashscope(needs_computer_use, monkeypatch):
    from openskydive_bridge import live_brain
    from .test_live_brain import ENV, FakeWire, act

    wire = FakeWire([[act(1, "finish", answer="Ready")]])
    monkeypatch.setattr(live_brain, "QwenWire", lambda env: wire)
    agent = JiuwenAgent({**ENV, "VAYUN_RUN_LOGS": "off", "VAYUN_LOCATE": "off"})
    try:
        agent._agent = agent._build()
        agent._agent.toolkit.connection = Connection()
        answer = await agent.run("Say Ready", "qwen-only", lambda kind, data: None, _allow)
        assert answer == "Ready"
        assert wire.instructions == live_brain.BRAIN_PROMPT
    finally:
        await agent.close()


def test_default_desktop_model_still_requires_its_key():
    from openskydive_bridge.model_config import MissingKey

    with pytest.raises(MissingKey, match="OPENROUTER_API_KEY"):
        JiuwenAgent({})._build()


def _agent(model: ScriptedModel, connection: Connection) -> JiuwenAgent:
    agent = JiuwenAgent(model.env)
    agent._agent = agent._build()
    agent._agent.toolkit.connection = connection
    # The scripted model's element numbers stand for a tree it read in this driver session (real_agent.STALE_IDS).
    agent.ledger.given('computer.app("Calculator").read(full=True)', "Tree: full")
    return agent


async def _allow(title: str, code: str) -> str | None:
    return None


async def _may_look(code: str) -> str | None:
    return None


_allow.may_look = _may_look  # as the bridge's Authorizer: the bridge's own looks (restart.py) are let through


def _messages(request: dict) -> list:
    return request["messages"]


async def test_each_model_call_only_adds_to_the_one_before(needs_computer_use):
    """No rewrite inside a turn: every request starts with the whole previous request, unchanged."""
    tree = "Window 0: \"Calculator\"; computer.app('Calculator').read(window=0).\nTree: full\n" + "\t1 button 7\n" * 40
    model = ScriptedModel([
        tool_reply(("computer_use", {"title": "Look", "code": "app = computer.app('Calculator'); app.read()"})),
        tool_reply(("computer_use", {"title": "Look again", "code": "app.read()"})),
        tool_reply(("computer_use", {"title": "And again", "code": "app.read()"})),
        text_reply("It shows 7."),
    ])
    connection = Connection(lambda name, inputs: tree)
    agent = _agent(model, connection)
    try:
        answer = await agent.run("What does Calculator show?", "c1", lambda kind, data: None, _allow)
    finally:
        await agent.close()
        model.close()
    assert answer == "It shows 7."
    # The model's three reads, after the apps listed once before the task's first computer_use call.
    assert [inputs["code"] for _, inputs in connection.calls][0] == OPENING_LIST  # listed at the task's start
    assert len(connection.calls) == 4
    assert len(model.requests) == 4
    for before, after in zip(model.requests, model.requests[1:]):
        assert _messages(after)[: len(_messages(before))] == _messages(before)
        assert len(_messages(after)) > len(_messages(before))


async def test_the_app_the_request_names_is_read_first_and_given_as_the_model_s_own_call(needs_computer_use):
    """The first look (first_look.py): the read is made before the first model call and is in that call's request as
    an assistant computer_use call and its tool reply, after the request; the request itself carries no window text."""
    import json

    from openskydive_bridge.first_look import look_code
    from openskydive_bridge.preamble import with_preamble

    tree = "Window 0: \"Calculator\".\nTree: full\n\t9 button 7"

    def answer(name, inputs):
        return "'Calculator' 1 window(s)\n'Finder' 0 window(s)" if "list_apps" in inputs["code"] else tree

    model = ScriptedModel([tool_reply(("computer_use", {"title": "Press 7", "code": 'computer.app("Calculator").element(9).click()'})),
                           text_reply("Pressed 7."), text_reply("Pressed 8.")])
    connection = Connection(answer)
    agent = _agent(model, connection)
    events = []
    try:
        for text, answer in (("In Calculator, press 7", "Pressed 7."), ("In Calculator, press 8", "Pressed 8.")):
            # As the session starts a run: the request with its preamble, the user's own words on the authorizer.
            # A next task in the same conversation keeps the first's history and takes its own look, under its own id.
            async def allow(title, code):
                return None

            allow.may_look, allow.asked_for = _may_look, text
            assert await agent.run(with_preamble("act", text, text), "f1", lambda kind, data: events.append((kind, data)),
                                   allow) == answer
    finally:
        await agent.close()
        model.close()
    codes = [inputs["code"] for _, inputs in connection.calls]
    assert codes[:3] == [OPENING_LIST, look_code("Calculator"), 'computer.app("Calculator").element(9).click()']
    first = _messages(model.requests[0])
    user, call, reply = first[-3:]
    assert user["role"] == "user" and "Tree: full" not in json.dumps(user)
    (tool_call,) = call["tool_calls"]
    assert call["role"] == "assistant" and tool_call["function"]["name"] == "computer_use"
    assert json.loads(tool_call["function"]["arguments"])["code"] == look_code("Calculator")
    assert reply["role"] == "tool" and reply["tool_call_id"] == tool_call["id"] and "9 button 7" in reply["content"]
    second = _messages(model.requests[1])
    assert second[: len(first)] == first  # the look stays where it was given: later calls only add
    ids = [call["id"] for message in _messages(model.requests[2]) for call in message.get("tool_calls") or []]
    assert len(ids) == 3 and len(set(ids)) == 3  # two looks and the click: no id given twice
    # The look is reported as any call is, so the session's checks learn from it (Authorizer.saw: element labels,
    # the task outcome) before the model's first call, as they would from the model's own read.
    kinds = [kind for kind, data in events if kind in ("tool_call", "tool_result")]
    assert kinds[:4] == ["tool_call", "tool_result", "tool_call", "tool_result"]
    assert events[[kind for kind, _ in events].index("tool_call")][1]["arguments"]["code"] == look_code("Calculator")
    assert "9 button 7" in str(next(data for kind, data in events if kind == "tool_result"))


async def test_the_system_prompt_and_tools_are_computer_uses(needs_computer_use):
    from computer_use_agent.prompt import system_prompt

    model = ScriptedModel([text_reply("Nothing to do.")])
    agent = _agent(model, Connection())
    try:
        await agent.run("Say hello", "c2", lambda kind, data: None, _allow)
    finally:
        await agent.close()
        model.close()
    request = model.requests[0]
    system = "\n".join(m["content"] for m in request["messages"] if m["role"] == "system")
    assert system.startswith(system_prompt(routing=False)[:200])
    assert [t["function"]["name"] for t in request["tools"]] == ["computer_use", "computer_use_reset", "run_plan"]
    assert "## run_plan" in system


async def test_an_agent_built_off_the_event_loop_runs_on_it(needs_computer_use):
    """The openJiuwen parts made in the build's worker thread (RealAgent._built) work on the loop."""
    model = ScriptedModel([
        tool_reply(("computer_use", {"title": "Look", "code": "app = computer.app('Calculator'); app.read()"})),
        text_reply("It shows 7."),
    ])
    connection = Connection(lambda name, inputs: "Tree: 7")
    agent = JiuwenAgent(model.env)
    await agent._built()
    agent._agent.toolkit.connection = connection
    try:
        answer = await agent.run("What does Calculator show?", "c-thread", lambda kind, data: None, _allow)
    finally:
        await agent.close()
        model.close()
    assert answer == "It shows 7."
    assert [inputs["code"] for _, inputs in connection.calls][-1] == "app = computer.app('Calculator'); app.read()"


@pytest.mark.parametrize("cls", [RealAgent, JiuwenAgent])
async def test_a_build_only_returns_the_agent_and_the_event_loop_keeps_it(needs_computer_use, cls):
    """The build runs in a worker thread: an agent it kept itself could be taken before the build ends."""
    model = ScriptedModel([])
    agent = cls(model.env)
    try:
        made = agent._build()
        assert made is not None and agent._agent is None
        await made.close()
    finally:
        model.close()


async def test_a_refused_computer_use_call_never_reaches_the_driver(needs_computer_use):
    model = ScriptedModel([
        tool_reply(("computer_use", {"title": "Send the email", "code": "app.element(3).click()"})),
        text_reply("I did not send it."),
    ])
    connection = Connection()
    asked = []

    async def refuse(title: str, code: str) -> str:
        asked.append((title, code))
        return "Not run: the user chose Skip. Do something else, or finish."

    agent = _agent(model, connection)
    try:
        await agent.run("Send the email", "c3", lambda kind, data: None, refuse)
    finally:
        await agent.close()
        model.close()
    assert asked == [("Send the email", "app.element(3).click()")]
    assert connection.calls == []
    tool_messages = [m for m in _messages(model.requests[1]) if m["role"] == "tool"]
    assert "the user chose Skip" in tool_messages[-1]["content"]


async def _stopped_within(agent: JiuwenAgent, wait: float) -> float:
    run = asyncio.create_task(agent.run("Do it", "c4", lambda kind, data: None, _allow))
    await asyncio.sleep(wait)
    started = time.monotonic()
    run.cancel()
    await asyncio.gather(run, return_exceptions=True)
    return time.monotonic() - started


async def test_a_stop_during_a_model_call_returns_within_a_second(needs_computer_use):
    model = ScriptedModel([text_reply("late")], delay=5.0)
    agent = _agent(model, Connection())
    try:
        assert await _stopped_within(agent, 0.5) < STOP_WITHIN
    finally:
        await agent.close()
        model.close()


async def test_a_stop_during_a_driver_call_returns_within_a_second(needs_computer_use):
    model = ScriptedModel([tool_reply(("computer_use", {"title": "Wait", "code": "app.read()"}))])
    connection = Connection(delay=5.0)
    agent = _agent(model, connection)
    try:
        assert await _stopped_within(agent, 0.5) < STOP_WITHIN
        assert len(connection.calls) == 1
    finally:
        await agent.close()
        model.close()


async def test_a_run_after_a_stop_still_works(needs_computer_use):
    model = ScriptedModel([text_reply("Fine."), text_reply("Fine.")])
    agent = _agent(model, Connection())
    try:
        model.delay = 5.0
        await _stopped_within(agent, 0.3)
        model.delay = 0.0
        assert await agent.run("Again", "c5", lambda kind, data: None, _allow) == "Fine."
    finally:
        await agent.close()
        model.close()


# ---- no model call while the run is held ---------------------------------------------------------

from openskydive_bridge.arbiter import (  # noqa: E402
    Arbiter, pause_button, resume_button, stop, user_input, voice_soft_hold,
)


class Held:
    """As the bridge's Authorizer here: every step let through, the run held and let go by a real Arbiter."""

    def __init__(self):
        self.arbiter = Arbiter()
        self.arbiter.begin(lambda kind, **fields: None)

    async def __call__(self, title: str, code: str, **kwargs) -> str | None:
        return None

    async def held(self) -> str:
        return await self.arbiter.held()

    async def admitted(self) -> None:
        await self.arbiter.admit()

    @property
    def holds(self) -> int:
        return self.arbiter.epoch


async def _until(condition, limit: float = 5.0) -> None:
    ends = time.monotonic() + limit
    while not condition():
        assert time.monotonic() < ends, "timed out"
        await asyncio.sleep(0.02)


def _held_during_a_call(answer_after: str) -> tuple[ScriptedModel, Connection]:
    """A model that reads the window, then answers; the read takes a second, so a hold lands while it runs."""
    model = ScriptedModel([
        tool_reply(("computer_use", {"title": "Read Notepad", "code": "app = computer.app('Notepad')\napp.read()"})),
        text_reply(answer_after),
    ])
    return model, Connection(delay=1.0)


async def test_a_pause_during_a_call_asks_the_model_nothing_until_resume(needs_computer_use):
    """Windows, 2026-12-21 (w-default-pause-1): the pause cut the call, the model was asked at once with the
    pause note as its reply, answered with no tool call, and the task ended done while paused."""
    model, connection = _held_during_a_call("Typed it.")
    agent, hold = _agent(model, connection), Held()
    run = asyncio.create_task(agent.run("Type it", "h1", lambda kind, data: None, hold))
    try:
        await _until(lambda: connection.calls)
        hold.arbiter.signal(pause_button("Paused"))
        await asyncio.sleep(1.5)  # long past the cut call: a model call now would be made while paused
        assert len(model.requests) == 1 and not run.done()
        hold.arbiter.signal(resume_button())
        assert await asyncio.wait_for(run, 5) == "Typed it."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert len(model.requests) == 2
    tool = [m for m in _messages(model.requests[1]) if m["role"] == "tool"][-1]
    assert "the user paused the task" in tool["content"]


async def test_a_stop_during_a_call_asks_the_model_nothing_more(needs_computer_use):
    model, connection = _held_during_a_call("Stopped.")
    agent, hold = _agent(model, connection), Held()
    run = asyncio.create_task(agent.run("Type it", "h2", lambda kind, data: None, hold))
    try:
        await _until(lambda: connection.calls)
        hold.arbiter.signal(stop())
        await asyncio.sleep(1.5)
        assert len(model.requests) == 1 and not run.done()
        started = time.monotonic()  # the session then cancels the run (Session._drive)
        run.cancel()
        await asyncio.gather(run, return_exceptions=True)
        assert time.monotonic() - started < STOP_WITHIN
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert len(model.requests) == 1


async def test_while_the_user_speaks_no_model_call_starts(needs_computer_use):
    """The hold kept while the user speaks (voice_soft_hold): the next model call waits until it is let go."""
    model, connection = _held_during_a_call("Typed it.")
    agent, hold = _agent(model, connection), Held()
    run = asyncio.create_task(agent.run("Type it", "h3", lambda kind, data: None, hold))
    try:
        await _until(lambda: connection.calls)
        hold.arbiter.signal(voice_soft_hold())
        await asyncio.sleep(1.5)
        assert len(model.requests) == 1 and not run.done()
        assert hold.arbiter.let_go_of_speaking()
        assert await asyncio.wait_for(run, 5) == "Typed it."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert len(model.requests) == 2


async def test_a_new_instruction_during_a_pause_is_read_by_the_first_model_call_after_it(needs_computer_use):
    model, connection = _held_during_a_call("Using 9 now.")
    agent, hold = _agent(model, connection), Held()
    run = asyncio.create_task(agent.run("Type 8", "h4", lambda kind, data: None, hold))
    try:
        await _until(lambda: connection.calls)
        hold.arbiter.signal(pause_button("Paused"))
        await asyncio.sleep(1.5)
        assert agent.steer("Use 9 instead")
        hold.arbiter.signal(resume_button())
        assert await asyncio.wait_for(run, 5) == "Using 9 now."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert len(model.requests) == 2
    steering = [m for m in _messages(model.requests[1]) if m["role"] == "user"][-1]
    assert "Use 9 instead" in steering["content"]


# ---- run_plan inside the agent ------------------------------------------------------------------

from openskydive_bridge.run import sends_input  # noqa: E402

# Header as the driver at 8f79c0b wrote it on a real desktop (macOS, 2026-12-16), instance id replaced.
# Calculator as the driver at 8f79c0b wrote it on a real desktop (tests/fixtures/driver-8f79c0b).


class CalculatorDriver:
    """Answers the driver calls of a Calculator that shows the keys pressed, delivered as the driver does
    (driver_delivery): a later read of the same connection gets only what changed, unless full=True."""

    def __init__(self):
        self.display = "0"
        self.delivery = Delivery()

    def __call__(self, name: str, inputs: dict) -> str:
        code = inputs.get("code", "")
        for key in ("7", "8", "9"):
            number = CALC_KEYS[key][0]
            if f".element({number}).click()" in code:
                self.display = key if self.display == "0" else self.display + key
                return self.delivery.receipt(f"Button {key}", "click", calculator(self.display))
        if ".read(" in code:
            return self.delivery.read(code, calculator(self.display))
        if code.startswith("print(computer.list_windows("):
            return "app=0 window=0 '计算器' (background app)"
        if code.startswith("computer.list_windows("):
            return ""  # as the driver: an expression's value is not shown
        return "ok"


def _press(number: int, label: str, shows: str | None = None, **extra) -> dict:
    expect = {"kind": "tree_text", "text": f"text {shows}"} if shows else {"kind": "none"}
    return {"kind": "click", "title": f"Press {label}", "element": number, "label": label, "expect": expect, **extra}


def _acts(connection: Connection) -> list[str]:
    return [inputs["code"] for name, inputs in connection.calls if name == "computer_use"
            and ".read(" not in inputs["code"] and "computer.list_windows(" not in inputs["code"]
            and "computer.list_apps(" not in inputs["code"]]


async def test_a_plan_that_proves_the_task_done_ends_it_without_another_model_call(needs_computer_use):
    model = ScriptedModel([tool_reply(("run_plan", {
        "app": "Calculator", "steps": [_press(9, "7", "7"), _press(10, "8", "78")],
        "done": True, "summary": "Calculator shows 78.",
    }))])
    connection = Connection(CalculatorDriver())
    events, asked = [], []

    async def allow(title, code):
        asked.append(title)
        return None

    agent = _agent(model, connection)
    try:
        answer = await agent.run("Type 78", "p1", lambda kind, data: events.append((kind, data)), allow)
    finally:
        await agent.close()
        model.close()
    assert answer == "Calculator shows 78."
    assert len(model.requests) == 1
    assert agent.ledger._planned is not None  # the PlanningRail took what the reply was planned on (id_ledger)
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()',
                                 'computer.app("Calculator").element(10).click()']
    # Every step and every read was put to the bridge first; the steps reached it as computer_use calls.
    # The tree, then the app's windows on screen, before the first step.
    assert asked == ["Check the app", "Check the app", "Press 7", "Check the app", "Press 8", "Check the app"]
    steps = [data for kind, data in events if kind == "tool_call"]
    assert [d["arguments"]["title"] for d in steps] == ["Press 7", "Press 8"]
    assert all(sends_input(d) for d in steps)


async def test_a_plan_that_fails_its_check_skips_the_rest_of_the_reply(needs_computer_use, monkeypatch):
    model = ScriptedModel([
        tool_reply(
            ("run_plan", {"app": "Calculator", "steps": [_press(9, "7", "9"), _press(10, "8")]}),
            ("computer_use", {"title": "Press 等于", "code": "computer.app('Calculator').element(24).click()"}),
        ),
        text_reply("It did not show 9."),
    ])
    connection = Connection(CalculatorDriver())
    asked = []

    async def allow(title, code):
        asked.append(title)
        return None

    from openskydive_bridge import plan_runner

    monkeypatch.setitem(plan_runner.TIMEOUTS, "tree_text", 0.2)
    agent = _agent(model, connection)
    try:
        answer = await agent.run("Show 9", "p2", lambda kind, data: None, allow)
    finally:
        await agent.close()
        model.close()
    assert answer == "It did not show 9."
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']
    assert "Press 等于" not in asked
    tools = [m for m in _messages(model.requests[1]) if m["role"] == "tool"]
    assert "the check failed" in tools[0]["content"] and "Steps after 1 were not run." in tools[0]["content"]
    assert "stopped before its end" in tools[1]["content"]


async def _risky_plan(answer: str | None) -> tuple[list, Connection, ScriptedModel]:
    model = ScriptedModel([
        tool_reply(("run_plan", {"app": "Calculator", "steps": [_press(9, "7"), _press(24, "等于", risky=True)]})),
        text_reply("Over to you."),
    ])
    connection = Connection(CalculatorDriver())
    asked = []

    async def authorize(title, code, *, risky=False):
        asked.append((title, risky))
        return answer if risky else None

    agent = _agent(model, connection)
    try:
        await agent.run("Compute", "p3", lambda kind, data: None, authorize)
    finally:
        await agent.close()
        model.close()
    return asked, connection, model


async def test_a_risky_step_in_a_plan_is_asked_about_and_not_run_on_a_no(needs_computer_use):
    asked, connection, model = await _risky_plan("Not run: the user chose Skip. Do something else, or finish.")
    assert ("Press 等于", True) in asked and ("Press 7", False) in asked
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']
    tool = [m for m in _messages(model.requests[1]) if m["role"] == "tool"][0]
    assert "2. Press 等于 -> Not run: the user chose Skip" in tool["content"]


async def test_a_risky_step_in_a_plan_runs_once_the_user_says_yes(needs_computer_use):
    asked, connection, _ = await _risky_plan(None)
    assert ("Press 等于", True) in asked
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()',
                                 'computer.app("Calculator").element(24).click()']


async def test_a_step_the_user_refuses_is_not_run(needs_computer_use):
    model = ScriptedModel([
        tool_reply(("run_plan", {"app": "Calculator", "steps": [_press(9, "7"), _press(10, "8"), _press(11, "9")]})),
        text_reply("Skipped."),
    ])
    connection = Connection(CalculatorDriver())

    async def skip_eight(title, code):
        return "Not run: the user chose Skip. Do something else, or finish." if title == "Press 8" else None

    agent = _agent(model, connection)
    try:
        await agent.run("Type 789", "p4", lambda kind, data: None, skip_eight)
    finally:
        await agent.close()
        model.close()
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']


async def test_a_stop_during_a_plan_returns_within_a_second(needs_computer_use):
    model = ScriptedModel([tool_reply(("run_plan", {"app": "Calculator", "steps": [_press(9, "7"), _press(10, "8")]}))])
    class SlowConnection(Connection):
        async def call(self, name, inputs):
            if ".click()" in inputs.get("code", ""):
                self.delay = 5.0
            else:
                self.delay = 0.0
            return await super().call(name, inputs)

    connection = SlowConnection(CalculatorDriver())
    agent = _agent(model, connection)
    try:
        assert await _stopped_within(agent, 0.8) < STOP_WITHIN
    finally:
        await agent.close()
        model.close()
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']
    # The step's input ends there: the driver was told to reset the worker running it (code_loop.limited).
    assert connection.resets == 1


# ---- the run log ----


def _logged_agent(model: ScriptedModel, connection: Connection, folder) -> JiuwenAgent:
    """Built by its first run, as in the app, with the stand-in connection put in once it is."""
    agent = JiuwenAgent({**model.env, "VAYUN_RUN_LOGS": str(folder)})
    build = agent._build

    def built():
        assembled = build()
        assembled.toolkit.connection = connection
        return assembled

    agent._build = built
    return agent


def _run_lines(folder) -> list[dict]:
    import json

    (path,) = list(folder.glob("*.jsonl"))
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


async def test_a_run_writes_its_timings_and_no_content(needs_computer_use, tmp_path):
    typed = "Dear Ann, the keys are under the mat"
    task = "Write the private note in TextEdit"
    note = {"kind": "type", "title": "Type the note", "text": typed, "expect": {"kind": "tree_text", "text": "Dear"}}
    model = ScriptedModel([tool_reply(("run_plan", {"app": "Calculator", "steps": [note]})), text_reply("Typed.")])
    agent = _logged_agent(model, Connection(CalculatorDriver()), tmp_path)
    try:
        assert await agent.run(task, "l1", lambda kind, data: None, _allow) == "Typed."
    finally:
        await agent.close()
        model.close()
    log = _run_lines(tmp_path)
    assert [line["event"] for line in log] == [
        "task_received", "agent_built", "apps_listed", "first_look", "driver_connected",
        "model_call_started", "model_call_ended", "plan", "tool_call",
        "model_call_started", "model_call_ended", "run_ended",
    ]
    assert log[0]["query_len"] == len(task) and log[-1]["result"] == "answered"
    assert log[0]["model"] == "m"  # the configured model, so a run says which brain it was
    assert [line["n"] for line in log if line["event"] == "model_call_ended"] == [1, 2]
    (plan,) = [line for line in log if line["event"] == "plan"]
    assert plan["steps"][0]["text_len"] == len(typed) and "execute_ms" in plan["steps"][0]
    assert set(plan["before"]) == {"tree_ms", "window", "on_screen", "on_screen_ms"}
    times = [line["t_ms"] for line in log]
    assert times == sorted(times)
    spent = sum(line["ms"] for line in log if line["event"] in ("agent_built", "driver_connected", "model_call_ended",
                                                               "tool_call"))
    assert spent <= log[-1]["t_ms"] + 1
    text = (tmp_path / next(tmp_path.glob("*.jsonl")).name).read_text(encoding="utf-8")
    assert typed not in text and "keys are under" not in text and task not in text and "Calculator\"" not in text


async def test_a_stopped_run_says_so_in_its_log(needs_computer_use, tmp_path):
    model = ScriptedModel([text_reply("late")], delay=5.0)
    agent = _logged_agent(model, Connection(), tmp_path)
    try:
        assert await _stopped_within(agent, 0.5) < STOP_WITHIN
    finally:
        await agent.close()
        model.close()
    log = _run_lines(tmp_path)
    assert log[-1] == {"event": "run_ended", "t_ms": log[-1]["t_ms"], "result": "stopped"}
    assert "model_call_started" in [line["event"] for line in log]


async def test_the_run_log_says_what_paused_the_task_and_what_let_it_go_on(needs_computer_use, tmp_path):
    model, connection = _held_during_a_call("Typed it.")
    session = Session(_logged_agent(model, connection, tmp_path), lambda event: None, confirm=False, scope=EveryApp())
    try:
        await session.handle(Command("start", {"task": "t1", "text": "Type it", "mode": "act"}))
        await _until(lambda: connection.calls)
        session._arbiter.signal(user_input("Paused: you used the mouse or keyboard"))
        await session.handle(Command("resume", {"task": "t1"}))
        await asyncio.wait_for(session._worker, 5)
    finally:
        await session.close()
        model.close()
    holds = [(line["event"], line["by"]) for line in _run_lines(tmp_path) if "by" in line]
    assert holds == [("paused", "user_input"), ("resumed", "resume_button")]


async def test_a_new_instruction_mid_plan_stops_it_and_is_read_at_the_next_model_call(needs_computer_use):
    """The framework's steering queue: the plan stops at its next step, and the model then reads
    the plan's result and the new instruction, appended after what it had."""
    model = ScriptedModel([
        tool_reply(("run_plan", {"app": "Calculator", "steps": [_press(9, "7"), _press(10, "8"), _press(11, "9")]})),
        text_reply("Using 9 now."),
    ])
    connection = Connection(CalculatorDriver())
    agent = _agent(model, connection)
    taken, kinds = [], []

    async def steer_at_eight(title, code, **kwargs):
        if title == "Press 8":
            taken.append(agent.steer("Use 9 instead"))
            assert "steer_read" not in kinds
        return None

    def heard(kind, data):
        # The app is told the instruction was read only when the model call that reads it is made.
        kinds.append(f"{kind}@{len(model.requests)}" if kind == "steer_read" else kind)

    try:
        answer = await agent.run("Type 789", "s1", heard, steer_at_eight)
    finally:
        await agent.close()
        model.close()
    assert taken == [True] and answer == "Using 9 now."
    assert [kind for kind in kinds if kind.startswith("steer_read")] == ["steer_read@1"]
    # Press 8 was being asked about when the instruction came: it does not run (review 1, item 8).
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']
    first, second = (_messages(request) for request in model.requests)
    assert second[: len(first)] == first  # only appended to
    tool, steering = second[len(first) + 1:]
    assert tool["role"] == "tool" and "2. Press 8 -> not run: the user gave a new instruction" in tool["content"]
    assert "The user changed the instruction: 1 of 3 steps ran" in tool["content"]
    assert steering["role"] == "user" and "Use 9 instead" in steering["content"]


async def test_a_new_instruction_with_no_run_going_is_not_taken(needs_computer_use):
    model = ScriptedModel([])
    agent = _agent(model, Connection(CalculatorDriver()))
    try:
        assert agent.steer("Use 9 instead") is False
    finally:
        await agent.close()
        model.close()


async def test_a_pause_while_a_plan_step_is_asked_about_reads_the_app_again_first(needs_computer_use):
    model = ScriptedModel([
        tool_reply(("run_plan", {"app": "Calculator", "steps": [_press(9, "7", "7"), _press(10, "8", "78")]})),
        text_reply("Done."),
    ])
    driver = CalculatorDriver()
    connection = Connection(driver)
    agent = _agent(model, connection)

    class Paused:
        holds = 0

        async def __call__(self, title, code, **kwargs):
            if title == "Press 8" and self.holds == 0:
                self.holds = 1  # paused here and resumed; meanwhile the user typed 5
                driver.display = "5"
            return None

    try:
        await agent.run("Type 78", "s2", lambda kind, data: None, Paused())
    finally:
        await agent.close()
        model.close()
    assert _acts(connection) == ['computer.app("Calculator").element(9).click()']
    tool = [m for m in _messages(model.requests[1]) if m["role"] == "tool"][0]
    assert "2. Press 8 -> not run: the run was paused, and since then the app is not as it was" in tool["content"]


async def test_run_plan_is_not_cut_by_the_frameworks_tool_timeout(needs_computer_use):
    """Waiting for the user is not tool time: the plan keeps its own budget (PLAN_BUDGET) instead."""
    from openskydive_bridge.jiuwen_tools import RunPlanTool
    from openskydive_bridge.plan_runner import PlanState

    card = RunPlanTool(lambda: None, PlanState()).card
    assert card.properties["resilience"]["timeout_s"] is None


async def test_a_run_plan_that_breaks_skips_the_rest_of_the_reply(needs_computer_use):
    from openskydive_bridge.jiuwen_tools import RunPlanTool
    from openskydive_bridge.plan_runner import PlanState

    class Broken:
        async def read(self, code):
            raise asyncio.CancelledError()

    state = PlanState()
    with pytest.raises(asyncio.CancelledError):
        await RunPlanTool(lambda: Broken(), state).invoke({"app": "Calculator", "steps": [_press(9, "7")]})
    assert state.blocked() is not None and "did not finish" in state.blocked()


# ---- a new instruction while a step is asked about (review 1, item 8); no openJiuwen needed ----------

class Toolkit:
    def __init__(self):
        self.calls = []

    async def call(self, name, inputs):
        self.calls.append(inputs["code"])
        raise AssertionError("the step ran")


async def test_a_step_asked_about_while_a_new_instruction_came_does_not_run():
    from openskydive_bridge.jiuwen_agent import ToolkitDesktop
    from openskydive_bridge.plan_runner import HELD
    from openskydive_bridge.steering import Steering

    steering = Steering()
    steering.started()

    async def answered_yes_after_a_new_instruction(title, code, risky=False):
        steering.push("make it 9 instead", halts=True)
        return None

    toolkit = Toolkit()
    desktop = ToolkitDesktop(toolkit, answered_yes_after_a_new_instruction, steered=steering.pending)
    assert await desktop.act("Send", "app.element(5).click()", risky=True) is HELD
    assert toolkit.calls == []


async def test_run_plan_s_own_read_hands_its_tree_to_the_bridge_s_labels():
    """(review 6, item 1) A read for run_plan goes to the connection and reports no tool_result: its tree
    reaches the Authorizer through the agent (JiuwenAgent._saw), so a later click on its button is asked about."""
    from types import SimpleNamespace

    from openskydive_bridge.jiuwen_agent import ToolkitDesktop

    tree = "Tree: full\n\t5 button Enviar\n"

    class Connection:
        async def call(self, name, inputs):
            return SimpleNamespace(isError=False, content=[SimpleNamespace(type="text", text=tree)])

    seen = []
    agent = JiuwenAgent({})
    agent._authorize = SimpleNamespace(saw=seen.append)
    desktop = ToolkitDesktop(SimpleNamespace(connection=Connection(), call=None), _allow, saw=agent._saw)
    reply = await desktop.read("app.read()")
    assert reply.ok and seen == [tree]


async def test_the_steps_ready_hook_runs_after_a_yes_just_before_the_step_and_never_otherwise():
    from types import SimpleNamespace

    from openskydive_bridge.jiuwen_agent import ToolkitDesktop
    from openskydive_bridge.plan_runner import HELD

    log, holds, steered = [], [0], [False]

    class Ran:
        async def call(self, name, inputs):
            log.append("step")
            return SimpleNamespace(success=True, data={"content": "ok"}, error=None)

    async def ready():
        log.append("ready")

    def answering(note=None, pause=False, steer=False):
        async def authorize(title, code, risky=False):
            log.append("asked")
            holds[0] += pause
            steered[0] = steer
            return note
        return authorize

    def desktop(authorize):
        return ToolkitDesktop(Ran(), authorize, holds=lambda: holds[0], steered=lambda: steered[0])

    await desktop(answering()).act("Tap", "code", ready=ready)
    assert log == ["asked", "ready", "step"]
    for authorize, answer in ((answering("Not run: Skip"), "Not run: Skip"), (answering(pause=True), HELD),
                              (answering(steer=True), HELD)):
        log.clear()
        assert await desktop(authorize).act("Tap", "code", ready=ready) == answer
        assert log == ["asked"]

    # The picture read itself is asked about and may wait out a pause or a new instruction: the step is not run.
    for change in ("pause", "steer"):
        async def paused_while_reading():
            log.append("ready")
            if change == "pause":
                holds[0] += 1
            else:
                steered[0] = True

        log.clear()
        steered[0] = False
        assert await desktop(answering()).act("Tap", "code", ready=paused_while_reading) == HELD
        assert log == ["asked", "ready"]


async def test_watch_and_clicks_question_through_the_agent_is_asked_even_with_confirmations_off():
    from openskydive_bridge.arbiter import Arbiter
    from openskydive_bridge.authorizer import Authorizer
    from openskydive_bridge.confirmation import Confirmations
    from openskydive_bridge.gate import Gate
    from openskydive_bridge.run import Run
    from openskydive_bridge.scope import EveryApp
    from openskydive_bridge.watch_click import click_code

    confirmations, asked = Confirmations(), []

    def emit(event):
        if event.type == "confirm":
            asked.append(event.fields["question"])
            confirmations.answer(event.fields["id"], False)

    run = Run("t1", emit)
    arbiter = Arbiter(lambda: confirmations.waiting)
    arbiter.begin(run.say)
    agent = JiuwenAgent({})
    agent._authorize = Authorizer(run, Gate("act", EveryApp(), confirm=False), confirmations, arbiter,
                                  on_refused=lambda title, code: None)
    code = click_code("Game", 50, 40)
    note = await agent._gated("Click the lit cell in Game at (50, 40), up to 3 times within 30 s", code,
                              always_ask=True)
    assert len(asked) == 1 and note is not None  # asked, and the "no" stands
    assert await agent._gated("Look at the app", 'computer.app("Game").read(view="image")') is None
    assert len(asked) == 1  # a read with confirmations off is not asked about


async def test_a_computer_use_call_after_a_new_instruction_is_not_run_or_asked_about():
    agent = JiuwenAgent({})
    asked = []

    async def authorize(title, code, risky=False):
        asked.append(title)
        agent._steering.push("make it 9 instead", halts=True)
        return None

    agent._authorize = authorize
    agent._steering.started()
    note = await agent._gated("Press 7", "app.element(9).click()")
    assert asked == ["Press 7"] and note is not None and "new instruction" in note
    note = await agent._gated("Press 8", "app.element(10).click()")
    assert asked == ["Press 7"] and "new instruction" in note


async def test_a_question_withdrawn_by_a_new_instruction_tells_the_model_of_the_instruction():
    """The bridge answers an open question no when a new instruction comes (Confirmations.withdraw): the model
    reads that the call did not run because of the instruction, not that you said no."""
    agent = JiuwenAgent({})

    from openskydive_bridge.authorizer import NOT_RUN

    async def withdrawn(title, code, **options):
        agent._steering.push("make it 20 instead", halts=True)
        return NOT_RUN["act"]

    agent._authorize = withdrawn
    agent._steering.started()
    assert await agent._gated("Send the reply", "app.element(5).click()") == STEERED_NOTE


async def test_another_reason_a_call_did_not_run_stands_after_a_new_instruction():
    """Private mode's note, say: the call was never going to run, and the model is told why."""
    agent = JiuwenAgent({})
    outside = "Not run: only TextEdit may be used in this task."

    async def out_of_scope(title, code, **options):
        agent._steering.push("make it 20 instead", halts=True)
        return outside

    agent._authorize = out_of_scope
    agent._steering.started()
    assert await agent._gated("Click in Mail", 'computer.app("Mail").element(5).click()') == outside


async def test_computer_use_code_that_calls_an_own_tool_is_not_run_or_asked_about():
    """(desktop 12-18) The model wrote computer.app("Google Chrome").watch_and_click(...) in computer_use code;
    the driver failed it in 5 ms with no word on what to do. Now it is not run, and the model is told to call the
    tool itself."""
    agent = JiuwenAgent({})
    asked = []

    async def authorize(title, code, risky=False):
        asked.append(title)
        return None

    agent._authorize = authorize
    # The check is code_check's, before the call is asked about: the authorize rail's screen, with this agent's
    # _gated as what asks.
    for code, name in (('computer.app("Google Chrome").watch_and_click(target="the blue square")', "watch_and_click"),
                       ('app = computer.app("Board")\nawait app.locate("the red swatch")', "locate"),
                       ("run_plan(app='Calculator', steps=[])", "run_plan")):
        note = await screen({"title": "Click", "code": code}, agent._gated)
        assert isinstance(note, str) and f"`{name}` is a tool of its own" in note
        assert f"Call the `{name}` tool directly" in note
    assert asked == []
    # Names in text, comments or other methods are not calls of the tools.
    for code in ('app.type("run_plan(")', "# watch_and_click later\napp.read()", "app.locate_point(1)",
                 "app.element(9).click()"):
        assert not isinstance(await screen({"title": "Click", "code": code}, agent._gated), str)
    assert len(asked) == 4


async def test_run_plan_keeps_nothing_of_a_plan_after_returning_it(needs_computer_use):
    """(review 1, item 13) The result, tree included, goes to the model and the run log, not into the tool."""
    from openskydive_bridge.jiuwen_tools import RunPlanTool
    from openskydive_bridge.plan_runner import PlanState

    tool = RunPlanTool(lambda: None, PlanState())
    assert not hasattr(tool, "outcomes")


async def test_an_instruction_while_the_run_starts_is_read_first_and_refuses_nothing(needs_computer_use):
    """(review 2, item 1) It came before the framework's queue was bound (the driver was connecting): the
    first model call reads it, and the reply's calls run as usual."""
    model = ScriptedModel([
        tool_reply(("computer_use", {"title": "Read", "code": 'computer.app("Calculator").read(view="tree")'})),
        text_reply("Done."),
    ])
    agent = None

    class SteeredWhileConnecting(Connection):
        async def start(self):
            await super().start()
            assert agent.steer("Use 9 instead")

    connection = SteeredWhileConnecting(CalculatorDriver())
    agent = _agent(model, connection)
    try:
        answer = await asyncio.wait_for(agent.run("Type 789", "s1", lambda kind, data: None, _allow), 10)
    finally:
        await agent.close()
        model.close()
    assert answer == "Done."
    assert any("Use 9 instead" in str(m.get("content")) for m in _messages(model.requests[0]))
    assert [name for name, _ in connection.calls if name == "computer_use"]  # the read ran


# --- what the agent reads off the run's authorize ------------------------------------------------------------------


def test_every_part_the_agent_reads_off_the_authorize_is_the_authorizers_own():
    from openskydive_bridge.authorizer import Authorizer
    from openskydive_bridge.jiuwen_agent import AUTHORIZER_PARTS

    missing = [name for name in AUTHORIZER_PARTS if not hasattr(Authorizer, name)]
    assert missing == []  # a renamed one would otherwise be a stand-in's fallback, a no-op, in every real run


async def test_watch_and_clicks_hooks_reach_the_runs_authorizer_and_only_a_stand_in_gets_the_fallbacks():
    from openskydive_bridge.authorizer import REPEAT_ENDED
    from openskydive_bridge.hands import NO_OVERLAY
    from openskydive_bridge.watch_click import click_code

    from .test_always_ask import agreement, authorizer_for

    authorizer, arbiter, _ = authorizer_for()
    agent = JiuwenAgent({})
    agent._authorize = authorizer  # noqa: SLF001 - the run's own, as run() sets it
    hooks = agent._agreement_hooks()  # noqa: SLF001
    token = agreement()
    click = click_code("Wizard", 200, 220, 0)
    assert await authorizer("Click Next repeatedly", click, always_ask=True, repeat=token) is None
    assert await authorizer("Click Next", click, repeat=token) is None
    hooks["revoke"](token)
    assert await authorizer("Click Next", click, repeat=token) == REPEAT_ENDED
    await asyncio.sleep(0)  # the question closes
    before = arbiter.epoch
    hooks["user_moved"]()
    assert arbiter.paused and arbiter.epoch == before + 1
    for name in ("hands_busy", "hands_free"):
        assert agent._part(name, None) == getattr(authorizer, name)  # noqa: SLF001

    agent._authorize = _allow  # noqa: SLF001 - a stand-in function: the fallbacks, which do nothing
    hooks["revoke"](token)
    hooks["user_moved"]()
    hooks["hands_free"](token)
    assert await hooks["hands_busy"](token, 5.0) == NO_OVERLAY and agent.holds() == 0


# --- the driver's agent cursor: off where the area mode can run ---------------------------------------------------

def test_the_agent_cursor_is_off_only_where_the_area_mode_can_run_and_an_explicit_setting_wins():
    assert driver_env({}, area_possible=True) == {"COMPUTER_USE_POINTER": "0"}
    assert driver_env({}, area_possible=False) == {}  # no local model: the cursor as the driver has it
    for value in ("1", "0", ""):  # set by whoever starts the bridge: the driver gets it as it is, nothing added
        assert driver_env({"COMPUTER_USE_POINTER": value}, area_possible=True) == {}


def test_the_area_mode_is_possible_only_with_a_local_model_off_the_cpu_with_text_recognition(monkeypatch):
    from openskydive_bridge import screen_text

    off = {"VAYUN_LOCATE": "off"}
    assert not area_possible(off, system="darwin")
    assert not area_possible({"VAYUN_LOCATE_DEVICE": "cpu"}, system="darwin")
    monkeypatch.setattr(screen_text, "unavailable", lambda system=None: "RapidOCR is not installed")
    assert not area_possible({}, system="linux")
    monkeypatch.setattr(screen_text, "unavailable", lambda system=None: None)
    assert not area_possible(off, system="linux")
    assert not area_possible({"VAYUN_LOCATE_DEVICE": "cpu"}, system="linux")


def test_the_cursor_setting_goes_into_the_drivers_launch_environment_and_keeps_the_rest():
    import dataclasses

    @dataclasses.dataclass(frozen=True)
    class Mcp:
        command: str
        env: dict = dataclasses.field(default_factory=dict)

    @dataclasses.dataclass(frozen=True)
    class Config:
        pause_on_user_input: bool = False
        mcp: Mcp | None = None

        def mcp_config(self):
            return self.mcp or Mcp("python", {"COMPUTER_USE_X": "1"})

    config = Config()
    assert with_driver_env(config, {}) is config
    changed = with_driver_env(config, {"COMPUTER_USE_POINTER": "0"})
    assert changed.mcp == Mcp("python", {"COMPUTER_USE_X": "1", "COMPUTER_USE_POINTER": "0"})
    assert changed.pause_on_user_input is False and config.mcp is None


def test_the_agents_own_configuration_launches_the_driver_without_the_cursor_where_the_area_mode_can_run(
        monkeypatch):
    pytest.importorskip("computer_use_agent")
    from openskydive_bridge import jiuwen_agent

    monkeypatch.setattr(jiuwen_agent, "area_possible", lambda env: True)
    config = JiuwenAgent({})._config()
    assert config.mcp_config().env.get("COMPUTER_USE_POINTER") == "0"
    assert config.pause_on_user_input is False and config.routing.enabled is False  # the rest as RealAgent has it
    assert "COMPUTER_USE_POINTER" not in (JiuwenAgent({"COMPUTER_USE_POINTER": "1"})._config().mcp_config().env)
    monkeypatch.setattr(jiuwen_agent, "area_possible", lambda env: False)
    assert "COMPUTER_USE_POINTER" not in JiuwenAgent({})._config().mcp_config().env


async def test_a_watch_and_click_call_with_no_run_in_charge_is_refused_not_an_error():
    from openskydive_bridge.real_agent import NO_RUN

    agent = JiuwenAgent({})  # no run yet: the agent's authorize refuses everything
    for options in ({"always_ask": True, "repeat": object(), "preview": "data:image/png;base64,AA==",
                     "screen_text": ["Lives left"], "target": "the lit cell"}, {"probe": True}):
        assert await agent._gated("Click in Board", "code", **options) == NO_RUN  # noqa: SLF001


def test_the_agents_gate_takes_every_option_the_authorizer_takes():
    # Stand-ins for the Authorizer take **keywords, so a new option the agent's gate does not pass on fails only
    # on the product path (the area mode's picture, once). The gate's options are the Authorizer's, by name.
    import inspect

    from openskydive_bridge.authorizer import Authorizer

    def options(function):
        return {name for name, parameter in inspect.signature(function).parameters.items()
                if parameter.kind is inspect.Parameter.KEYWORD_ONLY}

    assert options(JiuwenAgent._gated) == options(Authorizer.__call__)  # noqa: SLF001


@pytest.mark.parametrize("brain, change", [("", "make it 20 instead"), ("qwen-omni", "[STEERING] make it 20 instead")])
async def test_once_the_run_has_read_its_last_instruction_it_takes_no_more(monkeypatch, brain, change):
    """After its last turn, the run clears the worker before it answers: words sent meanwhile are not taken (the
    app gives them back) instead of being said to be taken and then lost."""
    agent = JiuwenAgent({"VAYUN_BRAIN": brain, "VAYUN_RUN_LOGS": "off"})
    agent._agent = object()  # built
    turns, late = [], []

    async def turn(self, query, conversation_id, on_event, authorize):
        turns.append(query)
        if len(turns) == 1:
            assert agent.steer("make it 20 instead")  # after the last model call: run as the next turn
        return "old answer"

    async def clears():
        late.append(agent.steer("and save it"))

    monkeypatch.setattr(RealAgent, "run", turn)
    monkeypatch.setattr(agent._worker, "clear", clears)
    await agent.run("make it 30", "c1", lambda kind, data: None, None)
    assert turns == ["make it 30", change]
    assert late == [False]


def test_the_apps_listed_at_a_task_s_start_go_with_its_request_only(monkeypatch):
    """restart.py: the first run of a task is given the listing; a follow-up instruction (whose words start with
    the steering marker for the brain) and the Qwen brain, which makes its own first look, are not."""
    from openskydive_bridge import live_brain

    agent = JiuwenAgent({})
    assert agent._gives_apps()
    agent._following = True
    assert not agent._gives_apps()
    brain = JiuwenAgent({live_brain.BRAIN_VARIABLE: live_brain.QWEN_OMNI})
    assert not brain._gives_apps()
