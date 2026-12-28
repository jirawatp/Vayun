"""Cloud voice: with "Approve confirmations by voice" on, a spoken yes or no answers the question on screen, through
the overlay, as its buttons do (live_voice.LiveVoice._answer_question, Session._open_question). Off by default. No
model, network or key: a fake backend says what the model answers, and a fake overlay answers as the real one does."""

import asyncio

import pytest

from openskydive_bridge import session as session_module
from openskydive_bridge.fake_agent import FakeAgent
from openskydive_bridge.live_port import ANSWER, INSTRUCTIONS, INSTRUCTIONS_WITH_ANSWERS, INTENT, LiveEvent
from openskydive_bridge.live_voice import ANSWERS_OFF

from .test_live_voice import App, FakeBackend, call, silence, tone

SEND = ("Send the reply", "app.element(5).click()")


class FakeQwen(FakeBackend):
    """A backend that is told of the question on screen, as the Qwen one is."""

    name = "qwen"

    def __init__(self):
        super().__init__()
        self.question = None
        self.opened_with = None

    def bind_question(self, question):
        self.question = question

    def bind_card(self, card):
        self.card = card

    async def open(self, instructions, tools, on_event):
        self.opened_with = (instructions, tuple(t["name"] for t in tools))
        await super().open(instructions, tools, on_event)


class Overlay:
    """Answers a spoken answer as the real overlay does: the same `answer` line its buttons send, unless it refuses
    (`refuse`: the question's picture is not on screen, say)."""

    def __init__(self, app, refuse=False):
        self.app, self.refuse, self.tasks = app, refuse, []
        inner = app.session._emit

        def emit(event):
            inner(event)
            if event.type == "voice_answer" and not self.refuse:
                fields = event.fields
                self.tasks.append(asyncio.get_running_loop().create_task(
                    app.send("answer", task=fields["task"], id=fields["id"], allow=fields["allow"])))

        app.session._emit = emit


async def until(app, kind, n=1):
    for _ in range(400):
        if len(app.of(kind)) >= n:
            return
        await asyncio.sleep(0.005)
    raise AssertionError(f"no {kind}: {[e.type for e in app.events]}")


async def asking(answers=True, steps=(SEND,), refuse=False, **voice):
    app = App(FakeAgent(list(steps)), backend=FakeQwen)
    app.live.providers = {"qwen": app.live._factory}
    app.overlay = Overlay(app, refuse=refuse)
    await app.send("set_live_voice", on=True, voice_provider="qwen", **({"voice_answers": True} if answers else {}), **voice)
    await app.start()
    await until(app, "confirm")
    return app


def ear(allow, evidence):
    """The ear's answer (RFC v2): kind answer, with the user's words it rests on."""
    return LiveEvent("call", call_id="c1", name="intent",
                     args={"kind": "answer", "answer": "allow" if allow else "deny", "evidence": evidence})


def results(app):
    return [s[2] for s in app.backend.sent if s[0] == "tool_result"]


@pytest.mark.parametrize("said, allow, steps", [("可以", True, 1), ("不要", False, 0)])
async def test_a_spoken_yes_or_no_answers_the_question_on_screen_as_its_button_would(said, allow, steps):
    app = await asking()
    await app.speak(said)
    await app.backend.says(ear(allow, said), LiveEvent("turn_done"))
    assert [e.fields for e in app.of("voice_answer")] == [{"task": "t1", "id": "c1", "allow": allow}]
    intent = app.of("voice_intent")[-1].fields
    assert intent == {"intent": ANSWER, "text": "", "heard": said, "done": True, "note": "allowed" if allow else "denied"}
    assert results(app) == ["allowed" if allow else "denied"]
    await until(app, "done")
    assert app.of("done")[0].fields["steps"] == steps
    await app.session.close()


async def test_with_the_switch_off_the_model_gets_no_answer_tool_and_an_answer_call_is_dropped():
    app = await asking(answers=False)
    await app.speak("可以")
    # One tool, intent (RFC v2): with the switch off its answer kind is refused, and the model is not told of answers.
    assert app.backend.opened_with == (INSTRUCTIONS, (INTENT,)) and app.backend.question is None
    await app.backend.says(call(ANSWER, allow=True), LiveEvent("turn_done"))
    assert not app.of("voice_answer")
    # Not delivered: the task stays paused past the card (P0, 2026-12-21), with the note why.
    assert [e.fields["intent"] for e in app.of("voice_intent")] == ["pause"]
    assert results(app) == [f"ignored: {ANSWERS_OFF}"]
    assert app.session._open_question() is None
    await app.session.close()


async def test_with_the_switch_on_the_model_is_told_and_gets_the_answer_tool():
    app = await asking()
    await app.speak("可以")
    assert app.backend.opened_with == (INSTRUCTIONS_WITH_ANSWERS, (INTENT,))
    assert app.backend.question() == ("c1", "")  # the question's words go only with the task's picture switch
    await app.session.close()


async def test_the_question_words_go_to_the_model_only_with_the_tasks_picture_switch():
    app = await asking(voice_screen=True)
    assert app.session._open_question() == ("c1", "Send the reply?")
    await app.session.close()


@pytest.mark.parametrize("answers", [True, False])
async def test_speaking_at_an_open_question_takes_no_hold_only_with_the_switch_on(answers):
    # The run already waits at the question; a hold while it is open would void the spoken yes (Authorizer).
    app = await asking(answers=answers)
    await app.live.speech_start()
    assert app.session._arbiter.paused is (not answers)
    await app.session.close()


async def test_no_question_open_answers_nothing():
    app = App(FakeAgent([("Reading", "app.read()")] * 3, step_delay=30), backend=FakeQwen)
    app.live.providers = {"qwen": app.live._factory}
    Overlay(app)
    await app.send("set_live_voice", on=True, voice_provider="qwen", voice_answers=True)
    await app.start()
    await app.speak("可以")
    await app.backend.says(call(ANSWER, allow=True), LiveEvent("turn_done"))
    assert not app.of("voice_answer")
    answer = [e for e in app.of("voice_intent") if e.fields["intent"] == ANSWER]
    assert answer[-1].fields["done"] is False
    assert results(app) == ["not done: no question is open"]
    assert app.session._arbiter.holder == "voice"  # not delivered: the task stays paused (P0, 2026-12-21)
    await app.session.close()


async def test_a_yes_said_to_one_question_never_answers_the_next():
    app = await asking(steps=(SEND, SEND))
    await app.live.speech_start()  # said while c1 is on screen
    await app.live.audio(b"\0" * 3200)
    await app.backend.says(LiveEvent("heard", text="可以"))
    await app.send("answer", task="t1", id="c1", allow=True)  # the button answered c1 meanwhile
    await until(app, "confirm", 2)
    await app.live.speech_end()
    await app.backend.says(ear(True, "可以"), LiveEvent("turn_done"))
    assert not app.of("voice_answer")
    assert results(app) == ["not done: say yes or no: the question is still open"]  # another card: not this one
    assert app.session._open_question() == ("c2", "")  # still open, for the button or the next sentence
    await app.session.close()


async def test_an_answer_the_overlay_refuses_is_not_done(monkeypatch):
    monkeypatch.setattr(session_module, "VOICE_ANSWER_WAIT_S", 0.05)
    app = await asking(refuse=True)
    await app.speak("可以")
    await app.backend.says(ear(True, "可以"), LiveEvent("turn_done"))
    assert len(app.of("voice_answer")) == 1  # handed over; the overlay's checks said no
    assert results(app) == ["not done: answer it on the screen"]
    assert app.session._open_question() == ("c1", "")
    await app.session.close()


async def test_a_refusal_the_overlay_explains_answers_nothing_and_voice_goes_on(monkeypatch):
    # The page's `voice_refused` line: this session waits its short wait as before, and the button still answers.
    monkeypatch.setattr(session_module, "VOICE_ANSWER_WAIT_S", 0.05)
    app = await asking(refuse=True)
    await app.speak("可以")
    said = asyncio.create_task(app.backend.says(ear(True, "可以"), LiveEvent("turn_done")))
    await until(app, "voice_answer")
    await app.send("voice_refused", task="t1", what="answer", id="c1", why="look")
    await said
    assert results(app) == ["not done: answer it on the screen"]
    assert app.session._open_question() == ("c1", "") and app.live.on
    await app.send("answer", task="t1", id="c1", allow=True)
    await until(app, "done")
    await app.session.close()


async def test_an_answer_with_no_yes_or_no_answers_nothing():
    app = await asking()
    await app.speak("嗯")
    await app.backend.says(call(ANSWER), LiveEvent("turn_done"))
    assert not app.of("voice_answer")
    assert results(app) == ["not done: say yes or no: the question is still open"]
    assert app.session._open_question() == ("c1", "")
    await app.session.close()


async def test_private_mode_answers_nothing():
    app = await asking()
    await app.send("private_mode", on=True)
    assert not app.live.on
    assert app.session._open_question() is None
    await app.session.close()


async def test_turning_voice_off_turns_the_switch_off_with_it():
    app = await asking()
    await app.send("set_live_voice", on=False)
    assert app.live.answers is False and app.session._open_question() is None
    await app.session.close()


async def test_the_gemini_voice_gets_the_switch_as_qwen_does():
    app = App(FakeAgent([SEND]))
    await app.send("set_live_voice", on=True, voice_answers=True)  # the default provider, Gemini
    assert app.live.on and app.live.provider == "gemini" and app.live.answers is True
    await app.session.close()


async def test_with_the_switch_off_the_backend_still_learns_a_card_is_open():
    app = await asking(answers=False)
    await app.speak("可以")
    assert app.backend.card() is True
    await app.session.close()


async def test_a_model_answer_the_words_do_not_say_leaves_the_question_open_and_a_later_yes_answers_it():
    # RFC v2: the ear's answer quoting words the user did not say answers nothing; the question stays open and
    # listening (voice never sends the user to the mouse), and the next "可以" answers it.
    app = await asking()
    await app.speak("让我想想")
    await app.backend.says(ear(True, "可以"), LiveEvent("turn_done"))
    assert not app.of("voice_answer") and app.session._open_question() == ("c1", "")
    assert results(app) == ["not done: say yes or no: the question is still open"]
    await app.speak("可以")
    await app.backend.says(ear(True, "可以"), LiveEvent("turn_done"))
    assert [e.fields for e in app.of("voice_answer")] == [{"task": "t1", "id": "c1", "allow": True}]
    assert results(app)[-1] == "allowed"
    await until(app, "done")
    await app.session.close()


async def test_the_model_only_talking_answers_nothing():
    app = await asking()
    await app.speak("不要")
    await app.backend.says(LiveEvent("said", text="好的，不发"), LiveEvent("turn_done"))
    assert not app.of("voice_answer") and app.session._open_question() == ("c1", "")
    await app.session.close()


async def test_a_no_at_an_open_card_answers_it_and_never_drops_a_queued_request():
    app = await asking()
    app.live._queued.append("打开备忘录")
    await app.speak("不要")
    await app.backend.says(ear(False, "不要"), LiveEvent("turn_done"))
    assert [e.fields["allow"] for e in app.of("voice_answer")] == [False]
    assert "cancel_next" not in [e.fields["intent"] for e in app.of("voice_intent")]
    await app.session.close()


# 2026-12-21: "行" rhymes with "停"; with a card open a bare yes word is never held as a near miss of a holding word,
# and the ear's answer quoting it answers the card (RFC v2: never this machine's words alone).
@pytest.mark.parametrize("said", ["行", "好", "可以", "是"])
async def test_a_bare_yes_word_answers_the_card_and_is_never_held(said):
    from .test_local_words import FakeSpotter
    app = await asking()
    app.live._spotter = FakeSpotter(said)
    await app.speak(said)
    await app.backend.says(ear(True, said), LiveEvent("turn_done"))
    assert [e.fields["allow"] for e in app.of("voice_answer")] == [True]
    assert app.session._arbiter.holder != "voice" and not app.session._arbiter.paused
    await until(app, "done")
    await app.session.close()


async def test_the_gpt_live_ear_gets_the_switches_as_gemini_does():
    app = App(FakeAgent([SEND]))
    app.live.providers = {"openai": app.live._factory}
    await app.send("set_live_voice", on=True, voice_provider="openai", voice_answers=True, voice_screen=True,
                   voice_screen_idle=True)
    assert app.live.on and app.live.provider == "openai" and app.live.answers is True
    assert app.session._voice_screen and app.session._voice_screen_idle


@pytest.mark.parametrize("said", ["删除吧", "确定", "确定删除", "删吧", "删掉吧"])
async def test_v81_turn_10_a_plain_yes_to_the_delete_card_answers_it(said):
    # v8.1 test, turn 10: a 3-character yes to the delete card was not taken (answer, done:false). RFC v2: the ear's.
    app = await asking()
    await app.speak(said)
    await app.backend.says(ear(True, said), LiveEvent("turn_done"))
    assert [e.fields["allow"] for e in app.of("voice_answer")] == [True]


async def test_the_gpt_live_ear_gets_the_switches_as_gemini_does():
    app = App(FakeAgent([SEND]))
    app.live.providers = {"openai": app.live._factory}
    await app.send("set_live_voice", on=True, voice_provider="openai", voice_answers=True, voice_screen=True,
                   voice_screen_idle=True)
    assert app.live.on and app.live.provider == "openai" and app.live.answers is True
    assert app.session._voice_screen and app.session._voice_screen_idle
    await app.session.close()
