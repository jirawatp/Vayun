"""What the app does before a spoken task's first model call: a read of the window in front, then more of the words."""

import asyncio

import pytest

from openskydive_bridge.authorizer import NOT_RUN
from openskydive_bridge.confirmation import STEERED_NOTE
from openskydive_bridge.early_speech import STARTED
from openskydive_bridge.opening import HELD, UNREAD, look_code
from openskydive_bridge.protocol import Command

from .jiuwen_stand_ins import Connection, ScriptedModel, text_reply, tool_reply
from .test_early_start import LISTEN, agent_with, ends, needs_computer_use  # noqa: F401 - a fixture
from .test_jiuwen_agent import _allow, _messages, _until
from .test_live_voice import App, Steerable

TREE = 'App: "Mail".\nTree: full\n0 window Mail\n\t34 button Newsletters'
CLICK = ("computer_use", {"title": "Open Newsletters", "code": 'app = computer.app("Mail")\napp.element(34).click()'})
TYPED = "Open Newsletters"


# ---- v2 cloud: the agent's own model client ------------------------------------------------------
def run_code(connection):
    return [inputs["code"] for name, inputs in connection.calls if name == "computer_use" and "list_apps" not in inputs["code"]]


async def test_the_first_model_call_has_the_window_and_more_words(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(CLICK), text_reply("Done.")], connection)
    agent.expect_more("In the mail")
    agent.look_first("Mail")
    run = asyncio.create_task(agent.run(STARTED + "In the mail", "o1", lambda kind, data: None, _allow))
    try:
        await _until(lambda: run_code(connection))
        await asyncio.sleep(0.1)
        assert model.requests == []  # the app waits for words, not the model
        assert ends(agent, "In the mail window, open Newsletters.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    first = _messages(model.requests[0])
    assert run_code(connection)[0] == 'app = computer.app("Mail")\napp.read(view="tree", full=True)'
    assert [m["role"] for m in first] == ["system", "user"] and "34 button Newsletters" in str(first[-1]["content"])
    assert "has finished speaking" in str(first[-1]["content"]) and "open Newsletters." in str(first[-1]["content"])
    assert len(model.requests) == 2 and run_code(connection)[1] == CLICK[1]["code"]  # its numbers were the model's to use


async def test_the_look_is_asked_about_and_a_refused_one_leaves_the_task_going(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([text_reply("Done.")], connection)
    agent.expect_more("In the mail")
    agent.look_first("Mail")
    asked = []

    async def refuse(title, code):
        asked.append(code)
        return "Not run: this app is not shared."

    run = asyncio.create_task(agent.run(STARTED + "In the mail", "o2", lambda kind, data: None, refuse))
    try:
        await _until(lambda: asked)
        await asyncio.sleep(0.05)
        ends(agent, "In the mail window, open Newsletters.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert run_code(connection) == []


async def test_a_typed_task_and_the_next_task_have_no_opening(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([text_reply("One."), text_reply("Two.")], connection)
    try:
        assert await agent.run(TYPED, "o3", lambda kind, data: None, _allow) == "One."
        agent.expect_more("In the mail")
        agent.look_first("Mail")
        run = asyncio.create_task(agent.run(STARTED + "In the mail", "o4", lambda kind, data: None, _allow))
        await _until(lambda: run_code(connection))
        run.cancel()
        await asyncio.gather(run, return_exceptions=True)
        connection.calls.clear()
        assert await agent.run(TYPED, "o5", lambda kind, data: None, _allow) == "Two."
    finally:
        await agent.close()
        model.close()
    assert run_code(connection) == [] and len(model.requests) == 2


def early_run(agent, words):
    agent.expect_more(words)
    agent.look_first("Mail")
    return asyncio.create_task(agent.run(STARTED + words, "h1", lambda kind, data: None, _allow))


async def test_the_window_is_not_sent_while_the_person_speaks_and_is_once_they_have_asked(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(LISTEN), tool_reply(LISTEN), text_reply("Done.")], connection)
    run = early_run(agent, "In the mail")
    try:
        await _until(lambda: len(model.requests) == 1)  # the pause after the first words
        agent.hear("In the mail window open the label called news")
        await _until(lambda: len(model.requests) == 2)
        assert run_code(connection)  # it was read
        ends(agent, "In the mail window, open the label called Newsletters.")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    for request in model.requests[:2]:
        assert "34 button" not in str(request) and HELD.format(app="Mail") in str(request["messages"])
    assert "34 button Newsletters" in str(model.requests[2]) and "stays on this computer" not in str(model.requests[2])


async def test_words_meant_for_somebody_else_send_no_window(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(LISTEN)] * 3, connection)
    run = early_run(agent, "Mum I will")
    try:
        await _until(lambda: len(model.requests) == 1)
        agent.hear("Mum I will call you back after lunch okay")
        await _until(lambda: len(model.requests) == 2)
    finally:
        run.cancel()  # the voice model called it no request
        await asyncio.gather(run, return_exceptions=True)
        await agent.close()
        model.close()
    assert "34 button" not in str(model.requests)


async def test_a_model_that_acted_on_the_words_gets_its_own_read_and_not_the_old_one(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE if "full=True" in inputs.get("code", "") else "newer")
    own = ("computer_use", {"title": "Read Mail", "code": 'app = computer.app("Mail")\napp.read()'})
    agent, model = agent_with([tool_reply(own), tool_reply(LISTEN), text_reply("Done.")], connection)
    run = early_run(agent, "In the mail")
    try:
        await _until(lambda: len(model.requests) == 2)
        await asyncio.sleep(0.1)
        ends(agent, "In the mail window, open Newsletters.")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert "newer" in str(model.requests[2]) and "34 button" not in str(model.requests)


async def test_a_typed_task_is_asked_as_with_early_start_off(needs_computer_use):  # noqa: F811
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    asked = []
    for switch in ("0", "1"):
        model = ScriptedModel([text_reply("Hi.")])
        agent = JiuwenAgent({**model.env, "VAYUN_EARLY_START": switch})
        agent._agent = agent._build()
        agent._agent.toolkit.connection = Connection()
        try:
            await agent.run(TYPED, "t1", lambda kind, data: None, _allow)
        finally:
            await agent.close()
            model.close()
        asked.append((model.requests[0]["tools"], model.requests[0]["messages"][0]))
    assert asked[0] == asked[1]


# ---- the session: which app is in front ----------------------------------------------------------
class Front:
    def __init__(self, name):
        self._name = name

    def front(self):
        return 7 if self._name else None

    def name(self, app):
        return self._name

    def bring_back(self, app):
        return True


class Looking(Steerable):
    def __init__(self):
        super().__init__([("Reading", "app.read()")] * 3, step_delay=1.0)
        self.looked = []

    def look_first(self, app):
        self.looked.append(app)

    def expect_more(self, words):
        pass

    def hear(self, words):
        pass


@pytest.mark.parametrize(("front", "shared", "expected"), [
    ("Mail", None, ["Mail"]), ("Notes", "Mail", [None]), (None, None, [None]), ('Bad"name', None, ['Bad"name'])])
async def test_an_early_start_names_the_app_in_front_when_the_task_may_see_it(front, shared, expected):
    from openskydive_bridge.scope import EveryApp, OneApp

    agent = Looking()
    session = App(agent=agent).session
    session._foreground = Front(front)
    session._scope = EveryApp() if shared is None else OneApp(shared)
    await session._start(Command("start", {"task": "t1", "text": "In the mail", "mode": "act", "early": True}))
    assert agent.looked == expected
    await session._halt()


@pytest.mark.parametrize(("front", "expected"), [
    (None, (None, "Gmail - Google Chrome")), (Front("Mail"), ("Mail", None))])
async def test_an_early_start_gives_the_front_windows_title_only_where_its_app_cannot_be_named(front, expected):
    class Titled(Looking):
        def look_first(self, app, title=None):
            self.looked.append((app, title))

    agent = Titled()
    session = App(agent=agent).session
    session._foreground, session._front_title = front, lambda: "Gmail - Google Chrome"
    await session._start(Command("start", {"task": "t1", "text": "In the mail", "mode": "act", "early": True}))
    assert agent.looked == [expected]
    await session._halt()


async def test_a_typed_start_looks_at_nothing():
    agent = Looking()
    app = App(agent=agent)
    app.session._foreground = Front("Mail")
    await app.session._start(Command("start", {"task": "t1", "text": "Open Newsletters", "mode": "act"}))
    assert agent.looked == []
    await app.session._halt()


# ---- the end of the sentence, while a step runs ---------------------------------------------------
PRESS = ("computer_use", {"title": "Open Newsletters", "code": 'computer.app("Mail").press_key("Down")'})
SELECT = ("computer_use", {"title": "Select all", "code": 'computer.app("Mail").press_key("cmd+a")'})


@pytest.mark.parametrize(("whole", "runs"), [("In the mail window, open Newsletters and select all.", True),
                                             ("In the mail window, open Newsletters, no, Inbox.", False)])
async def test_the_step_under_way_goes_on_when_the_sentence_only_ends(needs_computer_use, whole, runs):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(PRESS, SELECT), text_reply("Done.")], connection)
    agent.expect_more("In the mail window, open Newsletters")

    async def ends_at_the_second_step(title, code):
        if title == "Open Newsletters":
            assert ends(agent, whole)
        return None

    try:
        assert await agent.run(STARTED + "In the mail window, open Newsletters", "s1", lambda kind, data: None,
                               ends_at_the_second_step) == "Done."
    finally:
        await agent.close()
        model.close()
    assert len(run_code(connection)) == (2 if runs else 0)
    told = str(_messages(model.requests[1]))
    assert whole in told and ("has finished speaking" in told) is runs


@pytest.mark.parametrize("step", [
    ("computer_use", {"title": "Type 12", "code": 'computer.app("Mail").type_text("12")'}),
    ("computer_use", {"title": "Go on", "code": 'computer.app("Mail").press_key("Return")'})])
async def test_a_number_or_return_planned_on_part_of_the_sentence_never_runs(needs_computer_use, step):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(PRESS, step), text_reply("Done.")], connection)
    agent.expect_more("Open Newsletters and type 12")

    async def ends_at_the_first_step(title, code):
        if title == "Open Newsletters":
            assert ends(agent, "Open Newsletters and type 129312")
        return None

    try:
        await agent.run(STARTED + "Open Newsletters and type 12", "s2", lambda kind, data: None, ends_at_the_first_step)
    finally:
        await agent.close()
        model.close()
    assert run_code(connection) == [PRESS[1]["code"]] and STEERED_NOTE in str(model.requests[1]["messages"])


async def test_numbers_of_a_window_that_was_kept_back_do_not_run(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(CLICK), tool_reply(LISTEN), text_reply("Done.")], connection)
    agent.ledger.renew()  # nothing given to the model in this driver session
    run = early_run(agent, "In the mail")
    try:
        await _until(lambda: len(model.requests) == 2)
        ends(agent, "In the mail window, open Newsletters.")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert CLICK[1]["code"] not in run_code(connection)


async def test_a_window_kept_back_stays_so_in_the_next_run_of_the_conversation(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(LISTEN), text_reply("Hi.")], connection)
    run = early_run(agent, "Mum I will")
    try:
        await _until(lambda: len(model.requests) == 1)
        run.cancel()
        await asyncio.gather(run, return_exceptions=True)
        agent.expect_more(None)
        await agent.run(TYPED, "h1", lambda kind, data: None, _allow)
    finally:
        await agent.close()
        model.close()
    assert len(model.requests) == 2 and "34 button" not in str(model.requests)


# ---- findings of the review ----------------------------------------------------------------------
async def test_no_request_has_a_call_that_the_model_did_not_make(needs_computer_use):  # noqa: F811
    """Google refuses a call without its own signature, which it puts on the calls its model makes."""
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([tool_reply(LISTEN), tool_reply(CLICK), text_reply("Done.")], connection)
    made = [call["id"] for reply in model.replies for call in reply.get("tool_calls") or ()]
    run = early_run(agent, "In the mail")
    try:
        await _until(lambda: len(model.requests) == 1)
        await asyncio.sleep(0.05)
        ends(agent, "In the mail window, open Newsletters.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    for request in model.requests:
        calls = [call["id"] for m in _messages(request) for call in m.get("tool_calls") or ()]
        assert calls == made[:len(calls)]
        assert all(m["tool_call_id"] in made for m in _messages(request) if m["role"] == "tool")
    assert run_code(connection)[-1] == CLICK[1]["code"]


async def test_an_early_task_stopped_before_it_ran_leaves_no_look_for_a_typed_one(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    agent, model = agent_with([text_reply("Four.")], connection)
    session = App(agent=agent).session
    session._foreground = Front("Mail")
    try:
        await session._start(Command("start", {"task": "t1", "text": "In the mail", "mode": "act", "early": True}))
        await session._halt()
        await session._start(Command("start", {"task": "t2", "text": "What is two plus two", "mode": "act"}))
        await _until(lambda: not session._running())
    finally:
        await agent.close()
        model.close()
    assert run_code(connection) == [] and len(model.requests) == 1
    assert "listen" not in str(model.requests[0]["tools"]) and "Mail" not in str(_messages(model.requests[0])[1:])


async def test_after_a_look_that_was_refused_the_models_own_read_counts(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: TREE)
    own = ("computer_use", {"title": "Read Mail", "code": look_code("Mail")})
    agent, model = agent_with([tool_reply(own), tool_reply(CLICK), text_reply("Done.")], connection)
    agent.ledger.renew()
    asked = []

    async def refuse_the_first(title, code):
        asked.append(code)
        return "Not run: the person is typing." if len(asked) == 1 else None

    agent.expect_more("In the mail")
    agent.look_first("Mail")
    run = asyncio.create_task(agent.run(STARTED + "In the mail", "r1", lambda kind, data: None, refuse_the_first))
    try:
        await _until(lambda: asked)
        await asyncio.sleep(0.05)
        ends(agent, "In the mail window, open Newsletters.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert UNREAD.format(app="Mail") in str(_messages(model.requests[0])[-1]["content"])
    assert run_code(connection) == [look_code("Mail"), CLICK[1]["code"]]


async def test_a_look_that_failed_is_not_shown_as_a_window(needs_computer_use):  # noqa: F811
    connection = Connection(lambda name, inputs: "ComputerUseError: app not found")
    agent, model = agent_with([text_reply("Done.")], connection)
    run = early_run(agent, "In the mail")
    try:
        await _until(lambda: run_code(connection))
        await asyncio.sleep(0.05)
        ends(agent, "In the mail window, open Newsletters.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    request = str(_messages(model.requests[0])[-1]["content"])
    assert UNREAD.format(app="Mail") in request and "ComputerUseError" not in request


@pytest.mark.parametrize("note", [HELD, UNREAD])
def test_a_note_about_a_window_says_how_to_read_all_of_it(note):
    """The driver gives a window's later reads as what changed, also when the model never saw the first."""
    assert "full=True" in note


async def test_app_notes_do_not_make_the_end_of_a_sentence_a_correction(needs_computer_use):  # noqa: F811
    agent, model = agent_with([], Connection())
    try:
        agent.expect_more("In the mail")
        agent._steering.started()
        agent.speech().ended = "In the mail open Newsletters"
        assert agent.steer("Notes for Mail: never delete. In the mail open Newsletters")
        assert agent.goes_on() and not agent.steered()
    finally:
        await agent.close()
        model.close()


async def test_a_task_does_not_wait_long_for_the_name_of_the_app_in_front():
    import time

    class Slow(Front):
        def front(self):
            time.sleep(0.6)
            return 7

    agent = Looking()
    session = App(agent=agent).session
    session._foreground = Slow("Mail")
    began = time.monotonic()
    await session._start(Command("start", {"task": "t1", "text": "In the mail", "mode": "act", "early": True}))
    assert time.monotonic() - began < 0.55 and agent.looked == [None]
    await session._halt()


async def test_only_a_question_that_is_open_is_withdrawn_at_the_mere_end_of_the_sentence():
    agent = Looking()
    agent.goes_on = lambda: True
    agent.steer = lambda text: True
    session = App(agent=agent).session
    await session._start(Command("start", {"task": "t1", "text": "Open Mail and press", "mode": "act", "early": True}))
    before = session._confirmations.withdrawals
    whole = Command("follow_up", {"task": "t1", "text": "Open Mail and press the second one", "steer": True})
    assert session._steer(whole) and session._confirmations.withdrawals == before  # the step under way goes on
    _, answer = session._confirmations.open()
    assert session._steer(whole) and answer.result() is False
    await session._halt()


async def test_a_question_withdrawn_at_the_end_of_the_sentence_is_not_told_as_your_no(needs_computer_use):  # noqa: F811
    agent, model = agent_with([], Connection())
    agent._steering.started()

    async def withdrawn(title, code, **options):
        agent._steering.push("the whole sentence", halts=False)
        return NOT_RUN["act"]

    agent._authorize = withdrawn
    try:
        assert await agent._gated("Read it", "app.read()") == STEERED_NOTE
    finally:
        await agent.close()
        model.close()
