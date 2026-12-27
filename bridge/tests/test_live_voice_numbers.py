"""Cloud voice: a request whose long number was heard only once is read back, and waits for the user's yes."""

import asyncio

import pytest

from openskydive_bridge.live_port import ONE_HEARING, LiveEvent
from openskydive_bridge.voice_numbers import heard_once, is_yes, needs_checking, read_back

from .test_early_start import EarlyApp
from .test_live_voice import SLOW, App, Steerable, call, ear
from .test_live_voice_clarify import Responds
from .test_local_words import FakeSpotter

PAY = "transfer 1500 to Anna"


@pytest.mark.parametrize("text", [PAY, "pay $25", "Open Calculator and add 129312 and 1231.", "账号00123456", "改成两千",
                                  "transfer fifteen hundred to Anna"])
def test_an_amount_an_account_or_a_long_number_needs_checking(text):
    assert needs_checking(text)


@pytest.mark.parametrize("text", ["", "add 5 and 6", "open the settings", "打开第一个文件", "check the account"])
def test_short_counts_and_sentences_without_numbers_do_not(text):
    assert not needs_checking(text)


def test_the_question_says_the_numbers_in_the_users_language():
    assert read_back("Add 129312 and 1231.") == "I heard 129312, 1231. Is that right?"
    assert read_back("把金额改成两千元") == "我听到的是两千，对吗？"
    assert read_back("transfer fifteen hundred") == "I heard “transfer fifteen hundred”. Is that right?"


def once(text):
    return LiveEvent("heard", text=text, reason=ONE_HEARING)


async def asked(words=PAY, spotter=None):
    """A running task that was told ``words``, heard once, and the question said after it."""
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, backend=Responds, spotter=spotter)
    await app.voice_on()
    await app.start()
    await app.speak()
    await app.backend.says(once(words), call("steer", text=words), LiveEvent("turn_done"), LiveEvent("turn_done"))
    return app, agent


async def test_failed_readback_cannot_leave_an_unseen_request_waiting_for_yes(monkeypatch):
    from openskydive_bridge import live_voice

    def invalid(_):
        raise ValueError("Unrepresentable number")

    monkeypatch.setattr(live_voice, "read_back", invalid)
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, backend=Responds)
    try:
        await app.voice_on()
        await app.start()
        await app.speak()
        await app.backend.says(once(PAY), call("steer", text=PAY), LiveEvent("turn_done"))
        assert app.live._unchecked is None
        assert app.session._arbiter.paused
        assert app.of("voice_alert")[-1].fields["text"] == live_voice.SAY_AGAIN
        await app.speak("yes")
        await app.backend.says(LiveEvent("turn_done"))
        assert not agent.steered and app.session._arbiter.paused
    finally:
        await app.session.close()


async def test_a_number_heard_once_is_read_back_and_the_task_waits():
    app, agent = await asked()
    said = [s for s in app.backend.sent if s[0] == "respond"]
    assert len(said) == 1 and read_back(PAY) in said[0][2]
    assert agent.steered == [] and app.session._running() and app.session._arbiter.paused
    assert app.of("voice_alert")[-1].fields["text"] == read_back(PAY)
    intent = app.of("voice_intent")[-1].fields
    assert intent["done"] is False and intent["note"] == read_back(PAY)
    assert "1500" not in str(app.marks)  # the run log says why, never the words
    await app.session.close()


@pytest.mark.parametrize("reply", [[], [call("steer", text="yes")], [call("resume")]], ids=["no call", "steer", "resume"])
async def test_a_clear_yes_gives_the_task_the_words_and_it_goes_on(reply):
    app, agent = await asked()
    await app.speak("Yes.")
    await app.backend.says(*reply, LiveEvent("turn_done"))
    assert len(agent.steered) == 1 and agent.steered[0].endswith(PAY)
    assert not app.session._arbiter.paused
    await app.session.close()


@pytest.mark.parametrize("answer", ["no", "continue", "is that right?", "what is the weather", "yes but no", "yes ไม่", "yes؟"])
async def test_anything_but_a_clear_yes_keeps_it_paused(answer):
    app, agent = await asked()
    await app.speak(answer)
    await app.backend.says(LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.speak("yes")  # too late: the yes no longer answers the question
    await app.backend.says(LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.session.close()


async def test_no_answer_keeps_it_paused_and_a_noise_does_not_use_the_question_up():
    app, agent = await asked()
    await app.speak()
    await app.backend.says(LiveEvent("progress", text="no_speech"), LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.speak("yes")
    await app.backend.says(LiveEvent("turn_done"))
    assert len(agent.steered) == 1
    await app.session.close()


async def test_corrected_words_go_with_the_request_and_it_goes_on():
    app, agent = await asked()
    await app.speak("no, 1900")
    await app.backend.says(call("start_task", text="no, 1900"), LiveEvent("turn_done"))
    assert len(agent.steered) == 1 and agent.steered[0].endswith("transfer 1500 to Anna, no, 1900")
    assert not app.session._arbiter.paused
    await app.session.close()


async def test_a_correction_heard_once_is_asked_about_too():
    app, agent = await asked()
    await app.speak()
    await app.backend.says(once("no, 1900"), call("steer", text="no, 1900"), LiveEvent("turn_done"), LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.speak("yes")
    await app.backend.says(LiveEvent("turn_done"))
    assert agent.steered[-1].endswith("transfer 1500 to Anna, no, 1900")
    await app.session.close()


async def test_a_yes_the_recognizer_here_hears_first_waits_for_the_cloud_s_words():
    spotter = FakeSpotter("yes")
    app, agent = await asked(spotter=spotter)
    await app.live.speech_start()
    await app.live.audio(b"\1" * 3200)
    await app.live.speech_end()
    assert agent.steered == []
    await app.backend.says(LiveEvent("heard", text="Yes."), LiveEvent("turn_done"))
    assert len(agent.steered) == 1 and not app.session._arbiter.paused
    await app.session.close()


async def test_a_new_task_heard_once_starts_only_after_a_yes():
    app = App(backend=Responds)
    await app.voice_on()
    await app.speak()
    await app.backend.says(once(PAY), call("start_task", text=PAY), LiveEvent("turn_done"), LiveEvent("turn_done"))
    assert app.of("voice_request") == []
    await app.speak("yes, go ahead")
    await app.backend.says(LiveEvent("turn_done"))
    assert [e.fields["text"] for e in app.of("voice_request")] == [PAY]


async def test_two_hearings_or_no_long_number_ask_nothing():
    for event in (LiveEvent("heard", text=PAY), once("open the settings page")):
        agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
        app = App(agent, backend=Responds)
        await app.voice_on()
        await app.start()
        await app.speak()
        await app.backend.says(event, call("steer", text=event.text), LiveEvent("turn_done"))
        assert len(agent.steered) == 1 and not any(s[0] == "respond" for s in app.backend.sent)
        await app.session.close()


@pytest.mark.parametrize("spoken, taken", [("transfer to Anna", False), ("transfer 999 to Anna", True), ("一下子就好", False),
                                           ("add 99", False)])
def test_three_figures_are_a_long_number(spoken, taken):
    assert needs_checking(spoken) is taken


def test_a_chinese_number_written_out_is_shown_in_its_language():
    assert heard_once("把金额改成两千元") == "听到的是两千" and heard_once("转账给安娜") == "听到的是转账给安娜"
    assert heard_once("transfer it") == "Heard: transfer it"


async def test_a_sentence_answered_after_the_user_spoke_again_keeps_that_it_was_heard_once():
    class Transcribes(Responds):
        transcribes_committed_audio_only = True  # as Gemini and Qwen: the words are the oldest open sentence's

    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, backend=Transcribes)
    await app.voice_on()
    await app.start()
    await app.speak()
    await app.live.speech_start()  # the next sentence has begun, and the reply to the first comes now
    await app.backend.says(once(PAY), call("steer", text=PAY))
    assert agent.steered == [] and app.of("voice_alert")[-1].fields["text"] == read_back(PAY)
    await app.session.close()


async def test_a_control_after_the_question_is_no_correction_and_the_log_says_it_was_read_back():
    app, agent = await asked()
    assert [f["why"] for e, f in app.marks if e == "live_intent"] == ["read_back"]
    await app.speak("wait")
    await app.backend.says(call("pause"), LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.session.close()


async def test_after_the_yes_the_next_change_is_an_ordinary_one():
    app, agent = await asked()
    await app.speak("yes")
    await app.backend.says(call("steer", text="yes"), LiveEvent("turn_done"))
    await app.speak("use the blue one")
    await app.backend.says(call("steer", text="use the blue one"), LiveEvent("turn_done"))
    assert agent.steered[-1].endswith("use the blue one") and PAY not in agent.steered[-1]
    assert len(agent.steered) == 2 and not app.session._arbiter.paused
    await app.session.close()


async def test_a_yes_in_the_next_task_confirms_nothing_of_the_last():
    app = App(backend=Responds)
    await app.voice_on()
    await app.speak()
    await app.backend.says(once(PAY), call("start_task", text=PAY), LiveEvent("turn_done"), LiveEvent("turn_done"))
    app.live.forget()  # another task began
    await app.speak("yes")
    await app.backend.says(LiveEvent("turn_done"))
    assert app.of("voice_request") == []


@pytest.mark.parametrize(("answer", "calls", "passed_on"), [
    ("yes go ahead please", [], "pay 1500"),
    ("no 1900 to anna", [call("start_task", text="no 1900 to anna")], "pay 1500")])
async def test_the_answer_to_a_number_read_back_starts_no_task_of_its_own(answer, calls, passed_on):
    app = EarlyApp(FakeSpotter(""), backend=Responds)
    await app.voice_on()
    await app.say("pay 1500")
    await app.finish("pay 1500")
    await app.backend.says(LiveEvent("heard", text="pay 1500", reason=ONE_HEARING), call("start_task", text="pay 1500"),
                           LiveEvent("turn_done"), LiveEvent("turn_done"))
    assert not app.of("voice_request")
    await app.say("no", answer)
    assert not app.of("voice_request")  # nothing early: a request waits for this answer
    await app.finish(answer)
    await app.backend.says(LiveEvent("heard", text=answer), *calls, LiveEvent("turn_done"))
    await asyncio.sleep(0.05)
    assert passed_on in app.of("voice_request")[-1].fields["text"] and app.session._running()
    await app.session.close()


async def test_a_number_question_of_an_earlier_task_does_not_hold_back_an_early_start():
    app = EarlyApp(FakeSpotter(""), backend=Responds)
    await app.voice_on()
    await app.say("pay 1500")
    await app.finish("pay 1500")
    await app.backend.says(LiveEvent("heard", text="pay 1500", reason=ONE_HEARING), call("start_task", text="pay 1500"),
                           LiveEvent("turn_done"), LiveEvent("turn_done"))
    assert app.live._request_waits()
    await app.send("start", task="typed", text="Open Notes", mode="act")  # typed instead of an answer
    assert not app.live._request_waits()
    await app.session.close()


# ---- with the ear's one tool (``intent``), which does not know that a number is being asked about ----
@pytest.mark.parametrize("kind", ["answer", "ack", "resume", "request", "change", "chat"])
async def test_a_clear_yes_confirms_whatever_kind_the_ear_makes_of_it(kind):
    app, agent = await asked()
    await app.speak("yes")
    await app.backend.says(ear(kind, "yes"), LiveEvent("turn_done"))
    assert len(agent.steered) == 1 and agent.steered[0].endswith(PAY)
    assert not app.session._arbiter.paused
    await app.session.close()


@pytest.mark.parametrize("kind", ["answer", "ack", "resume", "question", "unclear"])
@pytest.mark.parametrize("said", ["ok", "yes but no", "is that right?", "continue"])
async def test_no_kind_of_the_ear_s_confirms_what_is_no_clear_yes(kind, said):
    app, agent = await asked()
    await app.speak(said)
    more = {"answer": "allow"} if kind == "answer" else {}
    await app.backend.says(ear(kind, said, **more), LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.session.close()


async def test_a_correction_by_the_ear_goes_with_the_request():
    app, agent = await asked()
    await app.speak("no, 1900")
    await app.backend.says(ear("change", "no, 1900"), LiveEvent("turn_done"))
    assert len(agent.steered) == 1 and agent.steered[0].endswith("transfer 1500 to Anna, no, 1900")
    await app.session.close()


async def test_a_correction_that_the_ear_quotes_with_another_number_is_not_passed_on():
    app, agent = await asked()
    await app.speak("no, 1900")
    await app.backend.says(ear("change", "no, 1800", needs_which=True), LiveEvent("turn_done"))
    assert agent.steered == [] and app.session._arbiter.paused
    await app.session.close()


@pytest.mark.parametrize(("words", "yes"), [("Yes, go ahead.", True), ("好的，可以", True), ("ok yes", True), ("对的", False),
                                            ("ok", False), ("可以吗", False), ("yes 1900", False), ("不可以", False),
                                            ("yes 可以", False), ("", False)])
def test_only_a_whole_clear_yes_is_one(words, yes):
    assert is_yes(words) is yes
