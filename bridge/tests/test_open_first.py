"""Opening the app a spoken request asks for before the brain's first call (open_first.py), on unless
VAYUN_OPEN_FIRST=0: the ear names the app, the bridge finds it among the closed apps the driver lists, opens and
reads it through the model's own checks, and tells the model truthfully that it did."""

import json
from types import SimpleNamespace

from openskydive_bridge import live_port
from openskydive_bridge.first_look import look_code
from openskydive_bridge.open_first import (CLOSED_MARK, ONLY_OPEN, OPEN_APP, OPENED_NOTE, SWITCH, Hints, choose_open,
                                           enabled, only_answer, split_listing, with_open_fields)
from openskydive_bridge.preamble import with_preamble
from openskydive_bridge.restart import with_apps

ON = {}  # on by default
OFF = {SWITCH: "0"}
RUNNING = "'Notes' 1 window(s)\n'Terminal' 1 window(s)"
CLOSED = ("'计算器' 0 window(s), also 'Calculator'\n'科学计算器' 0 window(s)\n'日历' 0 window(s), also 'Calendar'\n"
          "'Google Chrome' 0 window(s)\n'Google Chrome for Testing' 0 window(s)\n'Vayun Helper' 0 window(s)")


def act(text):
    """A request as the session sends it in Act mode: the preamble names the request's language (#292)."""
    return with_preamble("act", text, text)


def test_the_switch_is_on_unless_set_to_0():
    assert enabled({}) and enabled({SWITCH: "1"}) and enabled({SWITCH: ""})
    assert not enabled({SWITCH: "0"}) and not enabled({SWITCH: " 0 "})
    assert enabled(ON) and enabled({SWITCH: " 1 "})


def test_only_start_task_gets_the_two_fields_and_today_s_tools_are_unchanged():
    before = json.dumps(live_port.TOOLS)
    tools = with_open_fields(live_port.TOOLS)
    assert json.dumps(live_port.TOOLS) == before
    start = next(t for t in tools if t["name"] == live_port.START_TASK)
    assert start["parameters"]["properties"]["open_app"] == OPEN_APP
    assert start["parameters"]["properties"]["only_open"] == ONLY_OPEN
    assert start["parameters"]["required"] == ["text", "open_app", "only_open"]
    others = [t for t in tools if t["name"] != live_port.START_TASK]
    assert others == [t for t in live_port.TOOLS if t["name"] != live_port.START_TASK]


def test_the_ear_s_one_tool_gets_the_two_fields_for_a_request_only_and_unrequired():
    before = json.dumps(live_port.INTENT_TOOL)
    (intent,) = with_open_fields((live_port.INTENT_TOOL,))
    assert json.dumps(live_port.INTENT_TOOL) == before
    props = intent["parameters"]["properties"]
    assert props["open_app"]["type"] == "string" and props["only_open"]["type"] == "boolean"
    assert "Only for kind request" in props["open_app"]["description"]
    assert intent["parameters"]["required"] == live_port.INTENT_TOOL["parameters"]["required"]


async def test_only_a_request_s_app_to_open_is_remembered(monkeypatch):
    from openskydive_bridge import open_first
    from openskydive_bridge.live_port import LiveEvent

    from .test_live_voice import App, call

    hints = Hints()
    monkeypatch.setattr(open_first, "HINTS", hints)
    monkeypatch.setenv(SWITCH, "1")
    app = App(backend=ToolsBackend)
    await app.voice_on()
    await app.speak("计算器怎么用")
    await app.backend.says(call("intent", kind="question", evidence="计算器怎么用", open_app="计算器", only_open=True),
                           LiveEvent("turn_done"))
    assert hints.take("计算器怎么用") is None  # a question opens nothing, whatever the ear filled in
    await app.session.close()


def test_a_hint_is_taken_once_for_the_same_words_and_only_while_fresh():
    now = [100.0]
    hints = Hints(clock=lambda: now[0])
    hints.remember(" 打开计算器，算 12*7 ", "计算器", False)
    hint = hints.take("打开计算器，算 12*7")
    assert (hint.app, hint.only) == ("计算器", False)
    assert hints.take("打开计算器，算 12*7") is None  # once
    hints.remember("打开日历", "日历", True)
    now[0] += hints.TTL_S + 1
    assert hints.take("打开日历") is None  # stale: a later typed task with the same words is not the spoken one
    hints.remember("打开日历", "", True)
    assert hints.take("打开日历") is None  # the ear named no app: nothing to remember


def test_the_listing_is_split_into_what_the_model_sees_and_the_closed_apps_kept_here():
    shown, closed = split_listing(f"{RUNNING}\n{CLOSED_MARK}\n{CLOSED}")
    assert shown == RUNNING
    assert ("计算器", 0, ("Calculator",)) in closed and len(closed) == 6
    assert split_listing(RUNNING) == (RUNNING, [])


def test_the_app_the_ear_names_is_opened_only_when_closed_named_in_the_words_and_one():
    running = [("Notes", 1, ()), ("Terminal", 1, ())]
    _, closed = split_listing(f"x\n{CLOSED_MARK}\n{CLOSED}")
    assert choose_open("计算器", "打开计算器，算 12*7", running, closed) == "计算器"
    assert choose_open("Calculator", "open calculator", running, closed) is None  # the words must name it as written
    assert choose_open("Calculator", "Calculatorを開いて", running, closed) == "计算器"  # by another of its names
    assert choose_open("calculator", "open Calculator", running, closed) == "计算器"  # the ear's case does not matter
    assert choose_open("科学计算器", "打开科学计算器", running, closed) == "科学计算器"  # the longer name it says
    assert choose_open("Notes", "Open Notes", running, closed) is None  # running: read as today, not opened
    assert choose_open("微信", "打开微信", running, closed) is None  # not installed
    assert choose_open("Chrome", "打开Chrome", running, closed) is None  # two apps it could be
    assert choose_open("日历", "打开计算器", running, closed) is None  # an app the words do not name
    assert choose_open("", "打开计算器", running, closed) is None
    assert choose_open("Vayun Helper", "open Vayun Helper", running, closed) is None  # never itself


class Toolkit:
    """The default agent's toolkit (as in test_first_look.py), whose listing has the closed apps when asked."""

    def __init__(self, read="Window 0: \"计算器\".\nTree: full\n0 button AC", running=RUNNING, closed=CLOSED, ok=True):
        self.read, self.running, self.closed, self.ok = read, running, closed, ok
        self.calls, self.listed = [], []
        self.connection = SimpleNamespace(call=self.connection_call)

    async def call(self, name, inputs):
        self.calls.append(inputs)
        return SimpleNamespace(success=self.ok, data={"content": self.read}, error=None if self.ok else "failed")

    async def connection_call(self, name, inputs):
        self.listed.append(inputs["code"])
        text = self.running + (f"\n{CLOSED_MARK}\n{self.closed}" if CLOSED_MARK in inputs["code"] else "")
        return SimpleNamespace(isError=False, content=[SimpleNamespace(type="text", text=text)])


def agent_with(toolkit, sent, env=ON, hints=None):
    from openskydive_bridge.real_agent import RealAgent

    class Agent:
        async def invoke(self, inputs):
            sent.append(inputs["query"])
            agent.given = agent.took_first_look()
            return {"output": "done"}

    agent = RealAgent(env)
    agent._refresh_apps(toolkit)
    agent._agent = Agent()
    agent._offers_look = True
    agent.given = None
    agent._hints = hints if hints is not None else Hints()
    return agent


def authorizing(asked, refuse=None, acts=True, words=""):
    """The run's authorize; ``acts``: the session's word that this run acts on apps (Act mode); ``words``: the user's
    own words, which the session gives with it (``asked_for``)."""
    async def authorize(title, code):
        asked.append((title, code))
        return refuse

    async def may_look(code):
        return None

    authorize.may_look = may_look
    authorize.acts_on_apps = acts
    authorize.asked_for = words
    return authorize


async def test_open_and_work_the_brain_starts_with_the_app_open_and_read_and_is_told_so():
    toolkit, sent, asked, hints = Toolkit(), [], [], Hints()
    hints.remember("打开计算器，算 12*7", "计算器", False)
    agent = agent_with(toolkit, sent, hints=hints)
    answer = await agent.run(act("打开计算器，算 12*7"), "c", lambda kind, data: None, authorizing(asked, words="打开计算器，算 12*7"))
    code = look_code("计算器")
    assert asked == [("Open 计算器", code)]  # asked as the model's own call would be: Private mode, sharing, the gate
    assert toolkit.calls == [{"title": "Open 计算器", "code": code}]
    assert sent == [with_apps(act("打开计算器，算 12*7"), RUNNING)]  # the model's listing is today's: no closed apps
    call, reply = agent.given
    assert json.loads(call["arguments"]) == {"title": "Open 计算器", "code": code}
    assert reply["content"] == toolkit.read + OPENED_NOTE.format(app="计算器")
    assert answer.startswith("done")  # (the fake toolkit has no worker for the reset note)


async def test_open_only_ends_without_the_brain():
    toolkit, sent, hints = Toolkit(), [], Hints()
    hints.remember("打开计算器", "计算器", True)
    agent = agent_with(toolkit, sent, hints=hints)
    answer = await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing([], words="打开计算器"))
    assert sent == [] and toolkit.calls  # no model call
    assert answer.startswith(only_answer("计算器", "打开计算器")) and answer.startswith("已打开计算器")  # as asked
    assert agent.took_first_look() is None


async def test_open_only_that_failed_goes_to_the_brain_with_the_failure():
    toolkit, sent, hints = Toolkit(read="ComputerUseError: no window", ok=False), [], Hints()
    hints.remember("打开计算器", "计算器", True)
    agent = agent_with(toolkit, sent, hints=hints)
    await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing([], words="打开计算器"))
    assert sent and agent.given[1]["content"].startswith("ComputerUseError: no window")


async def test_nothing_is_opened_with_the_switch_off_with_no_hint_or_when_refused():
    for env, hinted, refuse in (((OFF), True, None), (ON, False, None), (ON, True, "Not run: Private mode")):
        toolkit, sent, asked, hints = Toolkit(), [], [], Hints()
        if hinted:
            hints.remember("打开计算器", "计算器", True)
        agent = agent_with(toolkit, sent, env=env, hints=hints)
        await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing(asked, refuse, words="打开计算器"))
        assert toolkit.calls == [] and sent and agent.given is None
        # The closed apps are listed only when a hint may open one.
        assert any(CLOSED_MARK in code for code in toolkit.listed) == (env is ON and hinted)


async def test_an_app_already_running_is_read_as_today_not_opened():
    toolkit, sent, asked, hints = Toolkit(read="Tree: full\n0 text area"), [], [], Hints()
    hints.remember("In Notes, add a line", "Notes", True)
    agent = agent_with(toolkit, sent, hints=hints)
    await agent.run(act("In Notes, add a line"), "c", lambda kind, data: None, authorizing(asked, words="In Notes, add a line"))
    assert asked == [("Read Notes", look_code("Notes"))] and sent  # the first look; the brain still runs
    assert agent.given[1]["content"] == "Tree: full\n0 text area"


class ToolsBackend:
    """A fake ear that keeps the tools it was opened with."""

    def __new__(cls):
        from .test_live_voice import FakeBackend

        backend = FakeBackend()
        opened = backend.open

        async def open_(instructions, tools, on_event):
            backend.tools = tools
            await opened(instructions, tools, on_event)

        backend.open = open_
        return backend


async def test_the_ear_offers_the_fields_and_its_answer_is_kept_for_the_words_only_with_the_switch_on(monkeypatch):
    from openskydive_bridge import open_first
    from openskydive_bridge.live_port import LiveEvent

    from .test_live_voice import App, call

    offered = open_first.offered
    monkeypatch.setattr(open_first, "offered", lambda env: offered(env, "darwin"))  # as on a Mac
    monkeypatch.delenv("VAYUN_AGENT", raising=False)
    monkeypatch.delenv("VAYUN_BRAIN", raising=False)
    for on in (False, True):
        hints = Hints()
        monkeypatch.setattr(open_first, "HINTS", hints)
        monkeypatch.setenv(SWITCH, "1" if on else "0")
        app = App(backend=ToolsBackend)
        await app.voice_on()
        await app.speak("打开计算器，算 12*7")
        await app.backend.says(call("intent", kind="request", evidence="打开计算器，算 12*7", open_app="计算器",
                                    only_open=False), LiveEvent("turn_done"))
        (intent,) = app.backend.tools  # the ear's one tool (#284)
        assert ("open_app" in intent["parameters"]["properties"]) == on
        hint = hints.take("打开计算器，算 12*7")  # the words the app is sent, which the task's request carries
        assert (hint is not None) == on
        if on:
            assert (hint.app, hint.only) == ("计算器", False)
        await app.session.close()


def test_the_listing_code_prints_today_s_lines_then_the_closed_apps_not_running_under_another_entry(capsys):
    from openskydive_bridge.open_first import with_closed
    from openskydive_bridge.restart import OPENING_LIST

    def app(name, running, windows=0, identifier=None, aliases=()):
        return SimpleNamespace(display_name=name, is_running=running, visible_window_count=windows,
                               identifier=identifier, aliases=aliases)

    every = [app("计算器", False, identifier="com.apple.calculator", aliases=("Calculator",)),
             app("gnome-calculator", True, 1, identifier="org.gnome.Calculator"),
             app("Calculator", False, identifier="org.gnome.Calculator"),  # Linux: the running one's installed entry
             app("Notes", True, 1, identifier="com.apple.Notes"), app("Maps", False, identifier="com.apple.Maps"),
             app("Helper", False)]  # no identity: never offered
    computer = SimpleNamespace(list_apps=lambda: every)
    exec(OPENING_LIST, {"computer": computer})
    today = capsys.readouterr().out
    exec(with_closed(OPENING_LIST), {"computer": computer})
    shown, closed = split_listing(capsys.readouterr().out)
    assert shown == today.rstrip("\n")
    assert closed == [("计算器", 0, ("Calculator",)), ("Maps", 0, ())]


async def test_dry_run_and_guide_never_open_and_always_ask_the_brain():
    for mode in ("dry", "guide"):
        toolkit, sent, asked, hints = Toolkit(), [], [], Hints()
        hints.remember("打开计算器", "计算器", True)
        agent = agent_with(toolkit, sent, hints=hints)
        await agent.run(with_preamble(mode, "打开计算器", "打开计算器"), "c", lambda kind, data: None,
                        authorizing(asked, acts=False, words="打开计算器"))
        assert toolkit.calls == [] and asked == [] and len(sent) == 1, mode  # the plan or the guide comes from the brain


async def test_the_session_says_only_an_act_run_acts_on_apps():
    from openskydive_bridge.protocol import parse_command
    from openskydive_bridge.scope import EveryApp
    from openskydive_bridge.session import Session

    seen = []

    class Agent:
        async def run(self, query, conversation_id, on_event, authorize):
            seen.append(getattr(authorize, "acts_on_apps", None))
            return "done"

    for mode in ("act", "dry", "guide"):
        session = Session(Agent(), lambda event: None, scope=EveryApp())
        await session.handle(parse_command(json.dumps(
            {"dir": "command", "type": "start", "task": mode, "text": "打开计算器", "mode": mode})))
        await session._worker
        await session.close()
    assert seen == [True, False, False]


async def test_a_typed_task_after_the_spoken_one_does_not_use_its_hint():
    now = [0.0]
    hints = Hints(clock=lambda: now[0])
    hints.remember("打开计算器", "计算器", True)
    assert hints.take("别的任务") is None
    assert hints.take("打开计算器") is None  # only the very next task may be the spoken one
    hints.remember("打开计算器", "计算器", True)
    now[0] += 6
    assert hints.take("打开计算器") is None  # the app starts a spoken request at once


async def test_a_follow_up_after_open_only_gives_the_brain_the_open():
    toolkit, sent, hints = Toolkit(), [], Hints()
    hints.remember("打开计算器", "计算器", True)
    agent = agent_with(toolkit, sent, hints=hints)
    await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing([], words="打开计算器"))
    assert sent == []
    await agent.run(act("再算 3+5"), "c", lambda kind, data: None, authorizing([], words="再算 3+5"))
    assert len(sent) == 1 and agent.given is not None  # the same conversation: the brain sees what was done
    assert json.loads(agent.given[0]["arguments"])["title"] == "Open 计算器"
    from openskydive_bridge.open_first import CARRIED_NOTE

    assert agent.given[1]["content"] == CARRIED_NOTE.format(app="计算器")  # what was done, not the old window


async def test_a_task_that_started_early_is_not_told_of_the_open_before_its_sentence_is_a_request():
    """Its words may be meant for somebody else: the open of the task before is not carried into it."""
    toolkit, sent, hints = Toolkit(), [], Hints()
    hints.remember("打开计算器", "计算器", True)
    agent = agent_with(toolkit, sent, hints=hints)
    await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing([], words="打开计算器"))
    agent._started_early = lambda: True  # as JiuwenAgent says of a run that its sentence's first words started
    await agent.run(act("再算 3"), "c", lambda kind, data: None, authorizing([], words="再算 3"))
    assert len(sent) == 1 and agent.given is None


# Review of 73797e7a.


def test_an_app_running_under_the_same_name_is_never_opened_again():
    # Linux: the app the user started has no identity, and its installed entry is listed as closed.
    assert choose_open("Firefox", "open Firefox", [("Firefox", 1, ())], [("Firefox", 0, ())]) is None
    assert choose_open("firefox", "open Firefox", [("Firefox", 1, ())], [("Firefox", 0, ())]) is None


def test_no_closed_app_is_listed_while_a_window_app_runs_without_identity(capsys):
    from openskydive_bridge.open_first import with_closed
    from openskydive_bridge.restart import OPENING_LIST

    def app(name, running, identifier=None, windows=None):
        return SimpleNamespace(display_name=name, is_running=running,
                               visible_window_count=int(running) if windows is None else windows,
                               identifier=identifier, aliases=())

    def closed_of(every):
        exec(with_closed(OPENING_LIST), {"computer": SimpleNamespace(list_apps=lambda: every)})
        return split_listing(capsys.readouterr().out)[1]

    installed = [app("Calculator", False, "org.gnome.Calculator.desktop"), app("Maps", False, "org.gnome.Maps.desktop")]
    # Linux: the user's gnome-calculator has no identity, so what is "closed" cannot be told: nothing is offered.
    assert closed_of([app("gnome-calculator", True), *installed]) == []
    assert closed_of([app("desktop-helper", True), *installed]) == []
    # A windowless process without identity does not say which window app it is (4 of 96 on this Mac, 12-22).
    assert closed_of([app("agent", True, windows=0), app("Notes", True, "com.apple.Notes"), *installed]) == [
        ("Calculator", 0, ()), ("Maps", 0, ())]


def test_a_name_two_apps_share_opens_neither():
    closed = [("Mail", 0, ("Post",)), ("Postbox", 0, ("Post",))]
    assert choose_open("Post", "open Post", [], closed) is None
    assert choose_open("Mail", "open Mail", [], closed) == "Mail"


def test_the_ear_s_name_must_be_the_app_s_whole_name_and_the_words_must_mean_that_app():
    closed = [("Microsoft Edge", 0, ()), ("计算器", 0, ("Calculator",)), ("科学计算器", 0, ())]
    assert choose_open("Microsoft", "open Microsoft Teams", [], closed) is None  # not Edge
    assert choose_open("Microsoft", "open Microsoft Edge", [], closed) is None  # the ear's name is not one of its names
    assert choose_open("Microsoft Edge", "open Microsoft Edge", [], closed) == "Microsoft Edge"
    assert choose_open("计算器", "打开科学计算器", [], closed) is None  # the words name the longer app
    assert choose_open("科学计算器", "打开科学计算器", [], closed) == "科学计算器"


def test_the_answer_to_an_open_only_request_is_in_the_request_s_language():
    from openskydive_bridge.open_first import only_answer

    assert only_answer("计算器", "打开计算器") == "已打开计算器。"
    assert only_answer("Calculator", "Open Calculator") == "Opened Calculator."


def test_an_app_named_like_the_mark_does_not_split_the_listing():
    tricky = f"'{CLOSED_MARK}' 1 window(s)\n'Notes' 1 window(s)"
    shown, closed = split_listing(f"{tricky}\n{CLOSED_MARK}\n'日历' 0 window(s), also 'Calendar'")
    assert shown == tricky and closed == [("日历", 0, ("Calendar",))]
    shown, closed = split_listing(tricky)
    assert shown == tricky and closed == []


async def test_a_follow_up_gets_no_element_numbers_from_the_open_and_none_after_a_while():
    now = [100.0]
    toolkit, sent, hints = Toolkit(), [], Hints(clock=lambda: now[0])
    hints.remember("打开计算器", "计算器", True)
    agent = agent_with(toolkit, sent, hints=hints)
    agent._clock = lambda: now[0]
    await agent.run(act("打开计算器"), "c", lambda kind, data: None, authorizing([], words="打开计算器"))
    await agent.run(act("再算 3+5"), "c", lambda kind, data: None, authorizing([], words="再算 3+5"))
    content = agent.given[1]["content"]
    assert "button" not in content and "read" in content.lower()  # what was done, no tree to click from
    hints.remember("打开计算器", "计算器", True)
    await agent.run(act("打开计算器"), "d", lambda kind, data: None, authorizing([], words="打开计算器"))
    now[0] += 600
    agent.given = None
    await agent.run(act("再算 3+5"), "d", lambda kind, data: None, authorizing([], words="再算 3+5"))
    assert agent.given is None  # too long ago: nothing carried


# --- On by default: the same checks as the model's own calls, and today's path whenever it cannot open ------------


def gated(scope, asked=None):
    """The run's authorize, judged by the real gate in Act mode as Authorizer does: ``may_look`` for the bridge's own
    listing, the call itself for the open (Private mode's scope refuses what reaches past the shared app)."""
    from openskydive_bridge.gate import Decision, Gate, OutOfScope

    gate = Gate("act", scope)

    def judged(title, code):
        decision = gate.check(title, code)
        if isinstance(decision, OutOfScope):
            return decision.note
        return None if decision is Decision.ALLOW else "Not run"

    async def authorize(title, code):
        if asked is not None:
            asked.append((title, code))
        return judged(title, code)

    async def may_look(code):
        return judged("", code)

    authorize.may_look, authorize.acts_on_apps = may_look, True
    return authorize


def test_private_mode_s_gate_refuses_the_closed_app_listing_and_an_open_outside_the_shared_app():
    from openskydive_bridge.gate import Gate, OutOfScope
    from openskydive_bridge.open_first import with_closed
    from openskydive_bridge.restart import OPENING_LIST
    from openskydive_bridge.scope import OneApp

    gate = Gate("act", OneApp("Notes"))
    assert isinstance(gate.check("", with_closed(OPENING_LIST)), OutOfScope)
    assert isinstance(gate.check("Open 计算器", look_code("计算器")), OutOfScope)


async def test_private_mode_opens_no_app_outside_the_shared_one_with_the_default_on():
    from openskydive_bridge.scope import OneApp

    toolkit, sent, asked, hints = Toolkit(), [], [], Hints()
    hints.remember("打开计算器，算 12*7", "计算器", False)
    agent = agent_with(toolkit, sent, env={}, hints=hints)
    authorize = gated(OneApp("Notes"), asked)
    authorize.asked_for = "打开计算器，算 12*7"
    await agent.run(act("打开计算器，算 12*7"), "c", lambda kind, data: None, authorize)
    assert toolkit.calls == [] and asked == [] and toolkit.listed == []  # nothing listed, opened or asked about
    assert sent == [act("打开计算器，算 12*7")] and agent.given is None  # the brain, as today


async def test_with_the_default_on_an_open_goes_through_the_gate_and_any_refusal_of_the_run_opens_nothing():
    """The open is judged by the real gate as the model's own call; a refusal the run's authorizer gives (a no, a
    pause or a stop as Authorizer reports them) opens nothing. That the arbiter refuses while paused or stopped is
    Authorizer's own (test_authorizer.py), unchanged here."""
    from openskydive_bridge.scope import EveryApp

    toolkit, sent, asked, hints = Toolkit(), [], [], Hints()
    hints.remember("打开计算器，算 12*7", "计算器", False)
    agent = agent_with(toolkit, sent, env={}, hints=hints)
    authorize = gated(EveryApp(), asked)
    authorize.asked_for = "打开计算器，算 12*7"
    await agent.run(act("打开计算器，算 12*7"), "c", lambda kind, data: None, authorize)
    assert asked == [("Open 计算器", look_code("计算器"))] and toolkit.calls  # the gate saw it and let it run
    for refusal in ("Not run: the user said no", "Paused", "Stopped"):  # a no, a pause, a stop: nothing opens
        toolkit, sent, hints = Toolkit(), [], Hints()
        hints.remember("打开计算器", "计算器", True)
        agent = agent_with(toolkit, sent, env={}, hints=hints)
        await agent.run(act("打开计算器"), "c", lambda kind, data: None,
                        authorizing([], refusal, words="打开计算器"))
        assert toolkit.calls == [] and sent  # the brain gets the task, as today


async def test_with_the_default_on_today_s_path_runs_when_the_ear_names_no_app_two_apps_or_a_running_one():
    for ear, words in ((None, "打开计算器"), ("Chrome", "打开Chrome"), ("Notes", "In Notes, add a line")):
        toolkit, sent, asked, hints = Toolkit(read="Tree: full\n0 text area"), [], [], Hints()
        if ear is not None:
            hints.remember(words, ear, True)
        agent = agent_with(toolkit, sent, env={}, hints=hints)
        await agent.run(act(words), "c", lambda kind, data: None, authorizing(asked, words=words))
        assert sent  # the brain gets the task
        assert all(not title.startswith("Open ") for title, _ in asked)  # nothing opened
        if ear == "Notes":  # running: the first look reads it, as with the switch off
            assert asked == [("Read Notes", look_code("Notes"))]


def test_the_ear_is_offered_the_fields_only_where_an_open_can_happen():
    from openskydive_bridge.open_first import offered

    assert offered({}, "darwin") and not offered({SWITCH: "0"}, "darwin")
    assert not offered({}, "linux") and not offered({}, "win32")  # their drivers do not list closed apps this needs
    assert not offered({"VAYUN_AGENT": "classic"}, "darwin")  # the classic agent never opens
    assert not offered({"VAYUN_BRAIN": "qwen-omni"}, "darwin")  # nor the Qwen brain
    # Nor the experimental brains: Gemini Live, whose one session is ear and brain, and the local brain.
    assert not offered({"VAYUN_BRAIN": "gemini-live"}, "darwin")
    assert not offered({"VAYUN_BRAIN": "qwen4-local"}, "darwin")
    assert not offered({"VAYUN_AGENT": "nonsense"}, "darwin")  # a choice the bridge refuses
