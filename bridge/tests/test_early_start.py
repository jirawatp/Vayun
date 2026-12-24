"""A spoken task that starts on its first words: through the real DeepAgent, and through the session and cloud voice."""

import asyncio

import pytest

from openskydive_bridge.early_speech import NOT_YET, NUMBER_NOT_YET, PLANNED_BEFORE, STARTED
from openskydive_bridge.live_port import LiveEvent
from openskydive_bridge.live_voice import SAY_AGAIN

from .jiuwen_stand_ins import Connection, ScriptedModel, text_reply, tool_reply
from .test_jiuwen_agent import _allow, _may_look, _messages, _until
from .test_live_voice import App, Steerable, call, ear
from .test_local_words import FakeSpotter

OPEN = ("computer_use", {"title": "Open Calculator", "code": 'app = computer.app("Calculator")\napp.read()'})
TYPE = ("computer_use", {"title": "Type the name", "code": 'computer.app("Calculator").type_text("Nora")'})
LISTEN = ("listen", {})


# ---- the agent -----------------------------------------------------------------------------------
@pytest.fixture
def needs_computer_use():
    pytest.importorskip("computer_use_agent")
    pytest.importorskip("mcp")


def agent_with(replies, connection, delay=0.0):
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    model = ScriptedModel(replies, delay)
    agent = JiuwenAgent({**model.env, "VAYUN_EARLY_START": "1"})
    agent._agent = agent._build()
    agent._agent.toolkit.connection = connection
    agent.ledger.given('computer.app("Calculator").read(full=True)', "Tree: full")
    return agent, model


def ends(agent, words):
    """The person has finished: voice hands the whole sentence over."""
    agent.speech().ended = words
    return agent.steer(words)


def ran(connection):
    return [inputs["title"] for _, inputs in connection.calls if inputs["title"] in ("Open Calculator", "Type the name")]


async def test_the_app_opens_while_the_person_speaks_and_the_rest_runs_after(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full\n\t1 text 0")
    agent, model = agent_with([tool_reply(OPEN), tool_reply(LISTEN), tool_reply(TYPE), text_reply("It is 11.")],
                              connection)
    agent.expect_more("Open Calculator and")
    run = asyncio.create_task(agent.run(STARTED + "Open Calculator and", "e1", lambda kind, data: None, _allow))
    try:
        await _until(lambda: ran(connection) == ["Open Calculator"])
        await _until(lambda: len(model.requests) == 2)
        await asyncio.sleep(0.2)
        assert ran(connection) == ["Open Calculator"] and not run.done()
        assert ends(agent, "Open Calculator, and add 5 and 6.")
        assert await asyncio.wait_for(run, 5) == "It is 11."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert ran(connection) == ["Open Calculator", "Type the name"]
    told = [m for m in _messages(model.requests[2]) if m["role"] == "tool"][-1]["content"]
    assert "has finished speaking" in told and "add 5 and 6." in told
    assert "STEERING" not in str(model.requests[2]["messages"])  # told once, by the listener


SUBMIT = ("computer_use", {"title": "Submit the form", "code": 'computer.app("Calculator").click(3)'})


async def test_typing_runs_while_the_person_speaks_and_submitting_waits(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full")
    agent, model = agent_with([tool_reply(TYPE), tool_reply(SUBMIT), tool_reply(LISTEN), tool_reply(SUBMIT),
                               text_reply("Done.")], connection)
    agent.expect_more("Add five and")
    run = asyncio.create_task(agent.run("Add five and", "e2", lambda kind, data: None, _allow))
    try:
        await _until(lambda: len(model.requests) == 3)
        assert [i["title"] for _, i in connection.calls if i["title"] in ("Type the name", "Submit the form")] == ["Type the name"]
        assert NOT_YET in str(_messages(model.requests[2]))
        ends(agent, "Add five and six, then submit.")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert [i["title"] for _, i in connection.calls if i["title"] == "Submit the form"] == ["Submit the form"]


async def test_an_answer_before_the_person_has_finished_does_not_end_the_task(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full")
    agent, model = agent_with([tool_reply(OPEN), text_reply("Calculator is open."), tool_reply(TYPE),
                               text_reply("It is 11.")], connection)
    agent.expect_more("Open Calculator and")
    run = asyncio.create_task(agent.run("Open Calculator and", "e3", lambda kind, data: None, _allow))
    try:
        await _until(lambda: len(model.requests) == 2)
        await asyncio.sleep(0.2)
        assert not run.done()
        ends(agent, "Open Calculator and add 5 and 6.")
        assert await asyncio.wait_for(run, 5) == "It is 11."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert "add 5 and 6." in str(_messages(model.requests[2])[-1])


async def test_the_whole_sentence_said_while_the_model_thinks_reaches_its_next_call(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full")
    agent, model = agent_with([tool_reply(OPEN), tool_reply(TYPE), text_reply("It is 11.")], connection, delay=0.3)
    agent.expect_more("Open Calculator and")
    run = asyncio.create_task(agent.run("Open Calculator and", "e4", lambda kind, data: None, _allow))
    try:
        await _until(lambda: len(model.requests) == 1)
        ends(agent, "Open Calculator and add 5 and 6.")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert "add 5 and 6." in str(_messages(model.requests[1]))


async def test_without_the_switch_there_is_no_listen_tool_and_no_early_start(needs_computer_use):
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    model = ScriptedModel([text_reply("Hi.")])
    agent = JiuwenAgent(model.env)
    agent._agent = agent._build()
    agent._agent.toolkit.connection = Connection()
    try:
        await agent.run("Hello", "e5", lambda kind, data: None, _allow)
    finally:
        await agent.close()
        model.close()
    assert "listen" not in [t["function"]["name"] for t in model.requests[0]["tools"]]


# ---- the session and cloud voice -----------------------------------------------------------------
class Early(Steerable):
    """An agent that can start on the first words."""

    def __init__(self):
        super().__init__([("Reading", "app.read()")] * 3, step_delay=30)
        self.first, self.heard, self.open = None, [], False

    def expect_more(self, words):
        self.first, self.open = words, words is not None

    def speech(self):
        return self if self.open else None

    def steer(self, text):
        self.open = False
        return super().steer(text)

    def hear(self, words):
        self.heard.append(words)


class EarlyApp(App):
    """The overlay's side too: it submits a voice request as a start, marked early when the request is."""

    def __init__(self, spotter, agent=None, **options):
        super().__init__(agent or Early(), spotter=spotter, early_start=True, **options)
        self.tasks = []
        emit = self.session._emit

        def relay(event):
            emit(event)
            if event.type == "voice_request" and event.fields["submit"]:
                early = {"early": True} if event.fields.get("early") else {}
                self.tasks.append(asyncio.get_running_loop().create_task(
                    self.send("start", task=f"v{len(self.tasks)}", text=event.fields["text"], mode="act", **early)))

        self.session._emit = self.session.live._emit = relay

    async def say(self, *partials):
        await self.live.speech_start()
        await self.say_more(*partials)

    async def say_more(self, *partials):
        for words in partials:
            self.live._spotter.partial = words
            await self.live.audio(b"\1" * 640)
            await asyncio.sleep(0.01)

    async def finish(self, words):
        self.live._spotter.final = words
        if self.live._turn.local:  # long enough for the model by now
            await self.live._hand_over(self.live._turn)
        await self.live.speech_end()


async def early_app(agent=None):
    app = EarlyApp(FakeSpotter(""), agent)
    await app.voice_on()
    return app


async def test_the_task_starts_on_the_first_words_and_the_agent_hears_the_rest():
    app = await early_app()
    await app.say("Open", "Open Calculator", "Open Calculator and", "Open Calculator and add 5")
    assert [e.fields.get("early") for e in app.of("voice_request")] == [True]
    assert app.session._running() and app.session._agent.first == "Open Calculator and"
    assert app.session._agent.heard == ["Open Calculator and add 5"]
    assert not app.session._arbiter.paused  # the opening sentence does not hold its own task
    await app.finish("Open Calculator and add 5 and 6")
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5 and 6."),
                           call("start_task", text="Open Calculator and add 5 and 6."), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert len(app.of("voice_request")) == 1  # the same task, not a second one
    assert not app.of("voice_queue") or not app.of("voice_queue")[-1].fields.get("texts")
    assert app.session._agent.steered[-1].endswith("Open Calculator and add 5 and 6.")
    assert app.session._running()
    await app.session.close()


def quoted(evidence):
    return LiveEvent("call", call_id="c1", name="intent", args={"kind": "request", "evidence": evidence})


SUM = "Open Calculator, and add 129312 plus 1231, no, 1232."


@pytest.mark.parametrize("evidence", [SUM, "add 129312 plus 1231", "1231, no, 1232"])
async def test_a_request_quoted_in_part_goes_on_whichever_of_its_numbers_the_quote_has(evidence):
    """Live, 2026-12-22: a sentence with a corrected number was refused as "the numbers don't match"."""
    app = await early_app()
    await app.say("Open Calculator and", "Open Calculator and add")
    await app.finish("Open Calculator and add 129312 plus 1231 no 1232")
    await app.backend.says(LiveEvent("heard", text=SUM), quoted(evidence), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.session._agent.steered[-1].endswith(SUM) and app.session._running()
    await app.session.close()


async def test_two_hearings_with_different_numbers_still_refuse_a_quoted_request():
    app = await early_app()
    await app.say("Open Calculator and", "Open Calculator and add")
    await app.finish("Open Calculator and add 129312 plus 1231")
    await app.backend.says(LiveEvent("heard", text="Open Calculator, and add 129321 plus 1231."), quoted("add 129321 plus 1231"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.session._agent.steered == [] and not app.session._running()
    await app.session.close()


@pytest.mark.parametrize(("local", "heard", "evidence"), [
    ("SET THE PRICE TO TWELVE FIFTY", "Set the price to 1250.", "set the price to 12.50"),
    ("SET THE PRICE TO TWELVE FIFTY", "Set the price to 12.50.", "set the price to 1250"),
    ("SET IT TO FIVE HUNDRED", "Set it to 500.", "set it to -500")])
async def test_a_quote_with_another_number_refuses_the_request(local, heard, evidence):
    app = await early_app()
    await app.say("Set the price", "Set the price to")
    await app.finish(local)
    await app.backend.says(LiveEvent("heard", text=heard), quoted(evidence), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.session._agent.steered == [] and not app.session._running()
    await app.session.close()


async def test_a_sentence_the_voice_model_takes_for_no_task_ends_what_began():
    app = await early_app()
    await app.say("Mum I will", "Mum I will call you")
    assert app.session._running()
    await app.finish("Mum I will call you back")
    await app.backend.says(LiveEvent("heard", text="Mum, I will call you back."), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert not app.session._running() and app.session._agent.steered == []
    assert [e.fields for e in app.of("stopped")] == [{"task": "v0", "withdrawn": True}] and app.live.on
    await app.session.close()


async def test_a_task_the_person_stops_is_not_said_to_be_withdrawn():
    app = await early_app()
    await app.say("Open Calculator and add")
    await app.send("stop", task="v0")
    assert [e.fields for e in app.of("stopped")] == [{"task": "v0"}]
    await app.session.close()


async def test_a_stop_word_or_a_short_sentence_starts_nothing_early():
    for words in ("wait a moment", "Open Calculator", "uh uh uh"):
        app = await early_app()
        await app.say(words)
        assert not app.of("voice_request"), words
        await app.session.close()


async def test_a_sentence_said_while_a_task_runs_holds_it_as_before():
    app = await early_app()
    await app.start()
    await app.say("Open Calculator and add")
    assert not app.of("voice_request") and app.session._arbiter.holder == "voice_soft"
    await app.session.close()


async def test_the_next_sentence_after_an_early_one_is_a_change_and_holds_the_hands():
    app = await early_app()
    await app.say("Open Calculator and add 5")
    await app.finish("Open Calculator and add 5")
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    await app.say("no use six")
    assert app.session._arbiter.holder == "voice_soft"
    await app.session.close()


async def test_an_agent_that_cannot_listen_starts_after_the_sentence_as_before():
    app = await early_app(Steerable([("Reading", "app.read()")] * 3, step_delay=30))
    await app.say("Open Calculator and add 5")
    assert not app.of("voice_request")
    await app.session.close()


async def test_early_start_is_off_unless_it_is_turned_on():
    app = App(Early(), spotter=FakeSpotter("Open Calculator and add"))
    await app.voice_on()
    await app.live.speech_start()
    await app.live.audio(b"\1" * 640)
    assert not app.of("voice_request")
    await app.session.close()


def command(kind, text, **fields):
    from openskydive_bridge.protocol import Command

    return Command(kind, {"task": "t1", "text": text, **fields})


async def test_a_request_after_a_finished_task_starts_early_too():
    agent = Early()
    session = App(agent).session
    asked = []
    agent.run = lambda query, *rest: asked.append(query) or asyncio.sleep(0, "Done.")
    await session._start(command("start", "Open Mail", mode="act"))
    await _until(lambda: not session._running())
    assert agent.first is None
    await session._follow_up(command("follow_up", "Open Calculator and", early=True))
    await _until(lambda: len(asked) == 2)
    assert agent.first == "Open Calculator and" and STARTED in asked[1] and STARTED not in asked[0]
    await session.close()


@pytest.mark.parametrize("early", [True, False])
async def test_a_finished_task_is_remembered_by_the_whole_sentence_it_was_asked_with(early):
    agent, over = Early(), asyncio.Event()
    session = App(agent).session

    async def run(*_):
        await over.wait()
        return "Done."

    agent.run = run
    await session._start(command("start", "Open Calculator and", mode="act", **({"early": True} if early else {})))
    said = asyncio.create_task(session._voice_hands().steer("Open Calculator and add 5 and 6."))
    await asyncio.sleep(0)
    await session._follow_up(command("follow_up", "Open Calculator and add 5 and 6.", steer=True))
    assert await said
    assert session._steer(command("follow_up", "Make it 7.", steer=True))  # a change is not the request
    over.set()
    await _until(lambda: not session._running())
    assert session._last_request == ("Open Calculator and add 5 and 6." if early else "Open Calculator and")
    await session.close()


@pytest.mark.parametrize(("risky", "step", "note"), [
    (True, ("Read it", "app.read()"), NOT_YET), (False, ("Send the mail", "app.element(3).click()"), NOT_YET),
    (False, ("Type 12", "app.element(3).click()"), NUMBER_NOT_YET), (False, ("Read it", "app.read()"), None)])
async def test_which_steps_wait_for_the_end_of_the_sentence(risky, step, note):
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    agent = JiuwenAgent({"VAYUN_EARLY_START": "1"})
    assert agent._waits(risky, *step) is None  # nobody is speaking
    agent.expect_more("Open the mail")
    assert agent._waits(risky, *step) == note


async def test_the_listen_tool_answers_when_nobody_speaks(needs_computer_use):
    from openskydive_bridge.jiuwen_tools import ListenTool

    tool = ListenTool(lambda: None)
    output = await tool.invoke({})
    assert output.success and "not speaking" in tool.render_for_llm(output)
    assert tool.card.idempotent is False  # the same call again gives newer words


async def test_a_request_said_whole_has_no_early_mark():
    app = await early_app()
    await app.say("Open Mail")
    await app.finish("Open Mail")
    await app.backend.says(LiveEvent("heard", text="Open Mail."), call("start_task", text="Open Mail."), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert [e.fields.get("early") for e in app.of("voice_request")] == [None]
    await app.session.close()


async def test_a_second_request_in_a_later_sentence_is_not_taken_for_the_first():
    app = await early_app()
    await app.start()
    await app.say("Open Calculator and add")  # said over a task: nothing starts early
    await app.finish("Open Calculator and add")
    turn = app.live._pending[0]
    assert app.live._to_early_task(turn, "start_task", "") == "start_task"
    turn.early = True
    assert app.live._to_early_task(turn, "start_task", "") == "steer" and app.live._to_early_task(turn, "pause", "") == "pause"
    assert app.live._to_early_task(turn, "start_task", "superseded") == "start_task"
    turn.task_epoch -= 1
    assert app.live._to_early_task(turn, "start_task", "") == "start_task"
    assert app.live._to_early_task(None, "start_task", "") == "start_task"
    await app.session.close()


async def test_words_said_after_the_early_task_ended_go_to_no_later_task():
    app = await early_app()
    await app.say("Open Calculator and")
    await app.session._halt()
    await app.start()
    await app.say_more("Open Calculator and add 5")
    assert app.session._agent.heard == []
    await app.session.close()


# ---- findings of the review of 22 December 2026 --------------------------------------------------
@pytest.mark.parametrize(("breath", "reply"), [(True, ()), (True, ("pause",)), (False, ("pause",))])
async def test_a_sentence_that_was_no_request_ends_its_task_also_when_spoken_over(breath, reply):
    app = await early_app()
    await app.say("Mum I will call you back")
    await app.finish("Mum I will call you back")
    if breath:
        await app.say("after lunch okay then")
    await app.backend.says(LiveEvent("heard", text="Mum, I will call you back."), *(call(name) for name in reply),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert not app.session._running()
    await app.session.close()


async def test_a_sentence_lost_with_its_connection_ends_its_task():
    app = await early_app()
    await app.say("Open Calculator and add")
    await app.finish("Open Calculator and add")
    await app.say("five and six please")
    await app.live._close()
    assert not app.session._running()
    await app.session.close()


async def test_voice_turned_off_during_the_sentence_ends_its_task():
    app = await early_app()
    await app.say("Open Calculator and add")
    await app.live.turn_off("The hourly limit is reached.")
    assert not app.session._running()
    await app.session.close()


async def test_voice_turned_off_after_the_sentence_leaves_its_task_going():
    app = await early_app()
    await app.say("Open Calculator and add 5")
    await app.finish("Open Calculator and add 5")
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    await app.live.turn_off()
    assert app.session._running()
    await app.session.close()


async def test_faint_speech_starts_nothing_early():
    app = await early_app()
    await app.live.speech_start()
    app.live._spotter.partial = "and now the news"
    await app.live.audio(b"\1\0" * 320, speech_s=0.5)
    assert not app.of("voice_request")
    await app.live.audio(b"\0\20" * 320, speech_s=0.5)  # the same voice, loud enough
    assert len(app.of("voice_request")) == 1
    await app.session.close()


async def test_a_task_stopped_before_it_began_leaves_nothing_for_the_next_one():
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    session = App(Early()).session
    agent = session._agent = JiuwenAgent({"VAYUN_EARLY_START": "1"})
    begun = []
    session._begin = lambda *args, **options: begun.append(args) or asyncio.sleep(0)  # it never runs
    await session._start(command("start", "Open Calculator and", mode="act", early=True))
    assert agent.speech() is not None
    await session._start(command("start", "Submit the form", mode="act"))
    assert agent.speech() is None and len(begun) == 2


async def test_a_step_planned_after_listen_in_the_same_reply_is_planned_again(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full")
    agent, model = agent_with([tool_reply(LISTEN, TYPE), text_reply("Done.")], connection)
    agent.expect_more("Type Nora")
    asked = []

    async def allow(title, code):
        asked.append(title)

    run = asyncio.create_task(agent.run("Type Nora", "e9", lambda kind, data: None, allow))
    try:
        await _until(lambda: len(model.requests) == 1)
        await asyncio.sleep(0.1)
        ends(agent, "Type Norah Jones")
        await asyncio.wait_for(run, 5)
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert ran(connection) == [] and "Type the name" not in asked
    assert PLANNED_BEFORE in str(model.requests[1]["messages"])


@pytest.mark.parametrize(("tree", "confirm", "confirm_all", "note"), [
    ("34 button Send", True, False, NOT_YET), ("34 button Send", False, False, NOT_YET),
    ("34 button Next", True, False, None), ("34 button Next", True, True, NOT_YET),
    ("34 button 7", True, False, NUMBER_NOT_YET)])
def test_a_step_waits_for_what_its_button_says_and_for_any_question(tree, confirm, confirm_all, note):
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    agent = JiuwenAgent({"VAYUN_EARLY_START": "1"})
    agent._authorize = authorizer_that_saw(tree, confirm, confirm_all)
    agent.expect_more("Open the mail")
    assert agent._waits(False, "Press the button", "app = computer.app(1)\napp.element(34).click()") == note


def authorizer_that_saw(tree, confirm, confirm_all):
    from openskydive_bridge.arbiter import Arbiter
    from openskydive_bridge.authorizer import Authorizer
    from openskydive_bridge.confirmation import Confirmations
    from openskydive_bridge.gate import Gate
    from openskydive_bridge.run import Run
    from openskydive_bridge.scope import EveryApp

    run = Run("t1", lambda event: None)
    authorize = Authorizer(run, Gate("act", EveryApp(), confirm, confirm_all), Confirmations(), Arbiter(),
                           on_refused=lambda title, code: None, on_allowed=lambda title, code: None, hands_off=None)
    authorize.saw(f'App: "Mail".\nTree: full\n0 window Mail\n\t{tree}')
    return authorize


# ---- the rail and its refusals --------------------------------------------------------------------
class Context:
    """What a rail is given of a call."""

    def __init__(self, exception=None):
        from types import SimpleNamespace

        self.exception, self.extra = exception, {}
        self.inputs = SimpleNamespace(response=None, tool_call=SimpleNamespace(id="c7"), tool_result=None, tool_msg=None)
        self.steered, self.continued = [], False

    def push_steering(self, text):
        self.steered.append(text)

    def request_model_continue(self):
        self.continued = True


async def test_the_rail_leaves_a_typed_task_and_a_failed_model_call_alone(needs_computer_use):
    from openskydive_bridge.early_speech import SpokenSoFar
    from openskydive_bridge.jiuwen_rails import EarlyRail

    typed = Context()
    await EarlyRail(lambda: None).after_model_call(typed)
    failed = Context(exception=RuntimeError("no answer"))
    await asyncio.wait_for(EarlyRail(lambda: SpokenSoFar("Open the")).after_model_call(failed), 1)
    assert not typed.continued and not failed.continued and typed.steered == failed.steered == []


async def test_a_call_after_listen_is_skipped_with_the_reason_as_its_result(needs_computer_use):
    from openskydive_bridge.early_speech import SpokenSoFar
    from openskydive_bridge.jiuwen_rails import EarlyRail

    speech, before, after = SpokenSoFar("Open the"), Context(), Context()
    rail = EarlyRail(lambda: speech)
    await rail.before_tool_call(before)
    speech.listened = True
    await rail.before_tool_call(after)
    assert before.extra == {} and after.extra == {"_skip_tool": True}
    assert after.inputs.tool_msg.content == PLANNED_BEFORE and after.inputs.tool_msg.tool_call_id == "c7"


@pytest.mark.parametrize("marked", ["risky", "always_ask"])
async def test_a_step_that_a_plan_marks_waits_whichever_mark_it_has(marked):
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    agent = JiuwenAgent({"VAYUN_EARLY_START": "1"})
    agent.expect_more("Open the mail")
    assert await agent._gated("Read it", "app.read()", **{marked: True}) == NOT_YET


async def test_nothing_starts_early_while_a_request_runs_starts_or_waits():
    app = await early_app()
    live = app.live
    assert live._may_start_early()
    live._queued.append("open mail")
    assert not live._may_start_early()
    live._queued.clear()
    live._request("open mail", "open mail", False)
    live._started_at = live._clock()
    assert live._starting() and not live._hands.running() and not live._may_start_early()
    await app.session.close()


# ---- findings of the second review ----------------------------------------------------------------
class SlowApp(EarlyApp):
    """An overlay that takes a moment to start what voice asks for."""

    wait = 0.15

    async def send(self, kind, **fields):
        if kind == "start":
            await asyncio.sleep(self.wait)
        await super().send(kind, **fields)


async def slow_app():
    app = SlowApp(FakeSpotter(""))
    await app.voice_on()
    return app


async def test_a_request_said_right_after_words_for_somebody_else_starts():
    app = await early_app()
    await app.say("Mum I will call you back")
    await app.finish("Mum I will call you back")
    await app.say("Open Mail")
    await app.finish("Open Mail")
    await app.backend.says(LiveEvent("heard", text="Mum, I will call you back."), LiveEvent("turn_done"))
    await app.backend.says(LiveEvent("heard", text="Open Mail."), call("start_task", text="Open Mail."), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert [e.fields["text"] for e in app.of("voice_request")][-1] == "Open Mail."
    assert app.session._running()
    await app.session.close()


async def test_the_answer_to_which_one_goes_on_with_the_request_that_was_asked_about():
    app = await early_app()
    await app.say("点那个按钮")
    await app.finish("点那个按钮")
    await app.backend.says(LiveEvent("heard", text="点那个按钮"), ear("request", "点那个按钮", needs_which=True), LiveEvent("turn_done"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert not app.session._running()
    await app.say("红色")
    await app.finish("红色的保存")
    await app.backend.says(LiveEvent("heard", text="红色的保存"), call("start_task", text="红色的保存"), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.of("voice_request")[-1].fields["text"] == "点那个按钮，红色的保存"
    await app.session.close()


async def test_a_sentence_answered_before_its_task_began_still_reaches_it():
    app = await slow_app()
    await app.say("Open Calculator and add")
    await app.finish("Open Calculator and add 5")
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x"),
                           LiveEvent("turn_done"))
    await _until(app.session._running)
    await _until(lambda: app.session._agent.steered)
    assert app.session._agent.steered[-1].endswith("Open Calculator and add 5.") and not app.live._queued
    await app.session.close()


@pytest.mark.parametrize("end", ["no request", "voice off"])
async def test_a_task_whose_sentence_is_over_before_it_began_ends_as_it_begins(end):
    app = await slow_app()
    await app.say("Mum I will call")
    if end == "voice off":
        await app.live.turn_off("The hourly limit is reached.")
    else:
        await app.finish("Mum I will call you")
        await app.backend.says(LiveEvent("heard", text="Mum, I will call you."), LiveEvent("turn_done"))
    await asyncio.gather(*app.tasks)
    await asyncio.sleep(0.02)
    assert app.tasks and not app.session._running()
    await app.session.close()


async def test_a_change_typed_while_the_person_speaks_is_not_the_end_of_their_sentence(needs_computer_use):
    connection = Connection(lambda name, inputs: "Tree: full")
    agent, model = agent_with([], connection)
    try:
        agent.expect_more("Open Calculator and")
        agent._steering.started()
        assert agent.steer("use the dark theme") and agent.speech() is not None and agent.steered()
        assert ends(agent, "Open Calculator and add 5") and agent.speech() is None
    finally:
        await agent.close()
        model.close()


async def test_a_typed_change_leaves_the_request_and_the_sentence_as_they_are():
    agent = Early()
    session = App(agent).session
    await session._start(command("start", "Open Calculator and", mode="act", early=True))
    agent.ended = None
    assert session._steer(command("follow_up", "use the dark theme", steer=True))
    assert session._run.asked_for == "Open Calculator and" and agent.ended is None
    await session.close()


async def test_a_connection_lost_while_a_request_is_handed_over_leaves_its_task_going():
    app = await early_app()
    await app.say("Open Calculator and add 5")
    await app.finish("Open Calculator and add 5")
    handing, go = asyncio.Event(), asyncio.Event()

    async def slowly(text):
        handing.set()
        await go.wait()
        return True

    app.live._hands.steer = slowly
    says = asyncio.create_task(app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x")))
    await handing.wait()
    await app.say("and then")
    await app.live._close()
    assert app.session._running()
    go.set()
    await asyncio.gather(says, return_exceptions=True)
    await app.session.close()


async def test_the_person_is_told_when_the_words_of_an_early_task_were_lost():
    app = await early_app()
    await app.say("Open Calculator and add")
    await app.finish("Open Calculator and add")
    await app.say("five and six please")
    await app.live._close()
    assert SAY_AGAIN in str([e.fields for e in app.of("voice_alert")])
    await app.session.close()


def test_a_step_that_would_ask_for_another_reason_waits_too():
    authorize = authorizer_that_saw("34 button Next", True, False)
    step = ("Press it", "app.element(34).click()")
    assert not authorize.asks(*step)
    authorize._missed = True  # an earlier step used the mouse in a way the gate did not see
    assert authorize.asks(*step) and not authorize.asks("Read it", "app.read()")
    authorize._missed, authorize.outcome = False, type("Overwrites", (), {"overwrite": True})()
    assert authorize.asks(*step)


# ---- a slow overlay, with early start on ---------------------------------------------
async def test_a_request_after_words_for_somebody_else_starts_also_when_the_overlay_is_slow():
    app = await slow_app()
    await app.say("Mum I will call you")
    await app.finish("Mum I will call you")
    await app.say("Open Mail")
    await app.finish("Open Mail")
    await app.backend.says(LiveEvent("heard", text="Mum, I will call you."), LiveEvent("turn_done"))
    await app.backend.says(LiveEvent("heard", text="Open Mail."), call("start_task", text="Open Mail."), LiveEvent("turn_done"))
    await asyncio.gather(*app.tasks)
    assert app.of("voice_request")[-1].fields["text"] == "Open Mail." and app.session._running()
    assert not app.live._queued
    await app.session.close()


async def test_a_task_that_starts_too_late_ends_as_it_begins_and_the_person_is_asked_again(monkeypatch):
    """The overlay takes no second request while the first is on its way: one sent then would be lost without a word."""
    from openskydive_bridge import live_voice

    monkeypatch.setattr(live_voice, "EARLY_WAIT_S", 0.1)
    app = await slow_app()
    app.wait = 0.4
    await app.say("Open Calculator and add")
    await app.finish("Open Calculator and add 5")
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x"),
                           LiveEvent("turn_done"))
    assert len(app.of("voice_request")) == 1
    said = app.of("voice_intent")[-1].fields
    assert said["done"] is False and "Say it again" in said["note"]
    await asyncio.gather(*app.tasks)
    await asyncio.sleep(0.02)
    assert not app.session._running()
    await app.session.close()


@pytest.mark.parametrize("next_words", ["Mum I will call you", "and add five and six"])
@pytest.mark.parametrize("answered", ["while they speak", "after the next sentence"])
async def test_a_request_runs_first_when_the_person_goes_on_before_its_reply(next_words, answered):
    """As with early start off: nothing starts on a sentence's first words while an older one waits for its reply."""
    app = await early_app()
    await app.say("Open Mail")
    await app.finish("Open Mail")
    await app.live.speech_start()
    reply = [LiveEvent("heard", text="Open Mail please."), call("start_task", text="x"), LiveEvent("turn_done")]
    app.live._pending[0].heard.append("Open Mail please.")
    if answered == "while they speak":
        await app.backend.says(*reply[1:])
    await app.say_more(next_words)
    assert not any(e.fields.get("early") and e.fields["text"] == next_words for e in app.of("voice_request"))
    await app.finish(next_words)
    if answered != "while they speak":
        await app.backend.says(*reply[1:])
    nothing = next_words.startswith("Mum")
    await app.backend.says(LiveEvent("heard", text=next_words), *([] if nothing else [call("start_task", text="x")]),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    whole = [e.fields["text"] for e in app.of("voice_request") if not e.fields.get("early")]
    asked = [e.fields["text"] for e in app.of("voice_steer")]
    assert (whole + asked)[0] == "Open Mail please." and app.session._running()
    assert app.live._queued == ([] if nothing else [next_words])
    await app.session.close()


async def test_an_older_sentence_does_not_move_to_the_task_that_begins():
    app = await early_app()
    await app.say("Open Mail")
    await app.finish("Open Mail")
    older = app.live._pending[0]
    await app.live.speech_start()
    before, app.live._task_epoch = app.live._task_epoch, app.live._task_epoch + 1
    app.live._keep_said(app.live._turn, before)
    assert older.task_epoch == before and app.live._turn.task_epoch == before + 1
    await app.session.close()


async def test_nothing_starts_early_while_a_start_that_was_given_up_may_still_come(monkeypatch):
    from openskydive_bridge import live_voice

    monkeypatch.setattr(live_voice, "EARLY_WAIT_S", 0.05)
    app = await slow_app()
    app.wait = 0.4
    for _ in range(2):
        await app.say("Open Calculator and add")
        await app.finish("Open Calculator and add 5")
        await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), LiveEvent("turn_done"))
    assert len(app.of("voice_request")) == 1
    await asyncio.gather(*app.tasks)
    await asyncio.sleep(0.02)
    assert not app.session._running() and app.live._may_start_early()
    assert [e.fields.get("withdrawn") for e in app.of("stopped")] == [True]
    await app.session.close()


async def test_a_sentence_given_up_with_no_words_heard_is_asked_for_again(monkeypatch):
    from openskydive_bridge import live_voice

    monkeypatch.setattr(live_voice, "EARLY_WAIT_S", 0.05)
    app = await slow_app()
    app.wait = 0.4
    await app.say("Open Calculator and add")
    await app.finish("Open Calculator and add 5")
    await app.backend.says(LiveEvent("turn_done"))
    assert SAY_AGAIN in str([e.fields for e in app.of("voice_alert")])
    await asyncio.gather(*app.tasks)
    await app.session.close()


async def test_a_long_answer_to_which_one_goes_on_with_the_request_too():
    app = await early_app()
    await app.say("点那个按钮")
    await app.finish("点那个按钮")
    await app.backend.says(LiveEvent("heard", text="点那个按钮"), ear("request", "点那个按钮", needs_which=True), LiveEvent("turn_done"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    await app.say("红色的保存按钮")  # enough to start early itself
    await app.finish("红色的保存按钮")
    await app.backend.says(LiveEvent("heard", text="红色的保存按钮"), call("start_task", text="红色的保存按钮"), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.session._agent.steered[-1].endswith("点那个按钮，红色的保存按钮")
    await app.session.close()


async def test_a_sentence_that_the_task_did_not_take_is_said_to_be_over_and_not_paused():
    app = await early_app()
    await app.say("Open Calculator and add 5")
    await app.finish("Open Calculator and add 5")

    async def refused(text):
        return False

    app.live._hands.steer = refused
    await app.backend.says(LiveEvent("heard", text="Open Calculator and add 5."), call("start_task", text="x"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    said = str([e.fields for e in app.of("voice_alert")])
    assert not app.session._running() and SAY_AGAIN in said and "Resume" not in said
    await app.session.close()


# ---- what one sentence's end changes, and what it does not ------------------------------------------
async def test_a_task_is_dropped_once_and_voice_that_is_off_asks_for_nothing():
    app = await early_app()
    await app.say("Open Calculator and add")
    turn = app.live._turn
    await app.live._drop_early(turn)
    await app.live._drop_early(turn)
    assert len(app.of("voice_alert")) == 1 and not app.session._running()
    await app.live.turn_off()
    turn.early, turn.task_epoch, app.live.on = True, app.live._task_epoch, False
    await app.live._drop_early(turn)
    assert len(app.of("voice_alert")) == 1
    await app.session.close()


async def test_which_one_still_goes_with_its_request_after_other_sentences():
    app = await early_app()
    for words in ("Mum I will call you", "after lunch okay then"):  # sentence and task numbers part ways
        await app.say(words)
        await app.finish(words)
        await app.backend.says(LiveEvent("heard", text=words), LiveEvent("turn_done"))
        await asyncio.sleep(0.02)
    await app.say("嗯")
    await app.live.speech_cancel()
    await app.say("点那个按钮")
    await app.finish("点那个按钮")
    await app.backend.says(LiveEvent("heard", text="点那个按钮"), ear("request", "点那个按钮", needs_which=True), LiveEvent("turn_done"),
                           LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    await app.say("红色")
    await app.finish("红色的保存")
    await app.backend.says(LiveEvent("heard", text="红色的保存"), call("start_task", text="红色的保存"), LiveEvent("turn_done"))
    await asyncio.sleep(0.02)
    assert app.of("voice_request")[-1].fields["text"] == "点那个按钮，红色的保存"
    await app.session.close()


async def test_a_change_typed_while_voice_hands_the_sentence_over_is_not_taken_for_it():
    agent = Early()
    session = App(agent).session
    await session._start(command("start", "Open Calculator and", mode="act", early=True))
    agent.ended = None
    said = asyncio.create_task(session._voice_hands().steer("Open Calculator and add 5"))
    await asyncio.sleep(0)
    typed = command("follow_up", "use the dark theme", steer=True)
    assert not session._ends_sentence(typed) and agent.ended is None
    assert session._ends_sentence(command("follow_up", " Open Calculator and add 5 ", steer=True)) and agent.ended is not None
    said.cancel()
    await asyncio.gather(said, return_exceptions=True)
    await session.close()


# ---- what the bridge reads for the model, in a task that started early ---------------------------
# A sentence may be meant for somebody else: until it has ended as a request, no request to the model carries the other
# apps that run, or a window the bridge read for it (the first look, open first). The model may still read an app
# itself, and the opening's read of the window in front stays on this computer as opening.py says.
OTHERS = "'Notes' 1 window(s)\n'Secret Mail' 1 window(s)\n'Calculator' 1 window(s)"
NOTES_TREE = "Window 0: \"Notes\".\nTree: full\n\t4 text SECRET-NOTE"


def _bridge_reads(name, inputs):
    code = inputs["code"]
    return OTHERS if "list_apps" in code else NOTES_TREE if '"Notes"' in code else "Tree: full"


def _early_allow(words):
    async def allow(title, code):
        return None

    allow.may_look, allow.asked_for, allow.acts_on_apps = _may_look, words, True
    return allow


@pytest.mark.parametrize("front", [None, "Notes"])
async def test_before_the_sentence_ends_no_request_carries_the_other_apps_or_a_window_the_bridge_read(
        needs_computer_use, front):
    from openskydive_bridge.preamble import with_preamble

    connection = Connection(_bridge_reads)
    agent, model = agent_with([tool_reply(LISTEN), text_reply("Done.")], connection)
    words = "In Notes, add"
    agent.expect_more(words)
    if front is not None:
        agent.look_first(front)  # #335's own read of the window in front: its text is held until the end
    run = asyncio.create_task(agent.run(with_preamble("act", STARTED + words, words), "e9", lambda kind, data: None,
                                        _early_allow(words)))
    try:
        await _until(lambda: len(model.requests) >= 1)
        await asyncio.sleep(0.2)
        before = str(model.requests)
        assert "Secret Mail" not in before and "SECRET-NOTE" not in before
        assert ends(agent, "In Notes, add a line.")
        assert await asyncio.wait_for(run, 5) == "Done."
    finally:
        run.cancel()
        await agent.close()
        model.close()
    assert "Secret Mail" not in str(model.requests)  # the running apps are not given to a task that started early


async def test_a_sentence_that_was_no_request_never_sends_the_other_apps_or_a_window(needs_computer_use):
    from openskydive_bridge.preamble import with_preamble

    connection = Connection(_bridge_reads)
    agent, model = agent_with([tool_reply(LISTEN), text_reply("Done.")], connection)
    words = "In Notes, the meeting"
    agent.expect_more(words)
    run = asyncio.create_task(agent.run(with_preamble("act", STARTED + words, words), "e10", lambda kind, data: None,
                                        _early_allow(words)))
    try:
        await _until(lambda: len(model.requests) >= 1)
        await asyncio.sleep(0.2)
    finally:
        run.cancel()  # the sentence was meant for somebody else: voice ends the task
        await agent.close()
        model.close()
    sent = str(model.requests)
    assert "Secret Mail" not in sent and "SECRET-NOTE" not in sent


async def test_a_task_that_starts_whole_still_gets_the_apps_and_the_first_look(needs_computer_use):
    from openskydive_bridge.preamble import with_preamble

    connection = Connection(_bridge_reads)
    agent, model = agent_with([text_reply("Done.")], connection)
    words = "In Notes, add a line."
    agent.expect_more(None)  # a typed task, or a sentence that started nothing early
    try:
        assert await agent.run(with_preamble("act", words, words), "e11", lambda kind, data: None,
                               _early_allow(words)) == "Done."
    finally:
        await agent.close()
        model.close()
    sent = str(model.requests)
    assert "Secret Mail" in sent and "SECRET-NOTE" in sent
