"""Cloud voice: the findings of the external review of 2026-12-19 (#171), each as a test that failed before its fix.
No model, network or key: a fake backend says what the model answers."""

import asyncio
import json
import threading

import pytest

from openskydive_bridge.arbiter import VOICE_SOFT
from openskydive_bridge.live_port import LiveEvent
from openskydive_bridge.live_voice import Ledger

from .test_live_voice import SLOW, App, FakeBackend, Steerable, call
from .test_local_words import FakeSpotter, spoken, to_model


# --- P2-3: a reply that comes while speech_end is still being sent ---------------------------------------------------

class AnswersAtOnce(FakeBackend):
    """A model whose whole reply arrives before ``speech_end`` returns (the replay's scripted model does this)."""

    reply = (LiveEvent("heard", text="wait a moment"), call("pause"), LiveEvent("turn_done"))

    async def speech_end(self):
        await super().speech_end()
        await self.says(*self.reply)


async def test_a_reply_that_comes_before_speech_end_returns_is_the_reply_to_that_sentence():
    app = App(backend=AnswersAtOnce)
    await app.voice_on()
    await app.start()
    await app.speak()
    assert [e.fields["intent"] for e in app.of("voice_intent")] == ["pause"]
    assert app.of("voice_intent")[0].fields["done"] is True
    assert app.live._pending == type(app.live._pending)()  # its reply ended: nothing owed
    await app.session.close()


# --- P2-6: speech_end that fails leaves no hold on ------------------------------------------------------------------

class BreaksAtSpeechEnd(FakeBackend):
    async def speech_end(self):
        raise ConnectionError("gone")


async def test_a_connection_that_breaks_at_the_end_of_a_sentence_lets_the_speaking_hold_go():
    app = App(backend=BreaksAtSpeechEnd)
    await app.voice_on()
    await app.start()
    await app.speak("open the settings please")
    await asyncio.sleep(0.05)
    assert app.session._arbiter.holder != VOICE_SOFT
    assert app.backend.closed and app.live._backend is None and not app.live._pending
    await app.session.close()


# --- P1-1: a reply to a sentence said during one task never acts on the next ----------------------------------------

async def test_a_late_reply_from_the_last_task_does_not_steer_the_next_one():
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent)
    await app.voice_on()
    await app.start()
    await app.speak("use my work email please")  # said during task 1; its reply is late
    await app.send("stop", task="t1")
    await asyncio.sleep(0.01)
    await app.send("start", task="t2", text="Write the summary", mode="act")
    await asyncio.sleep(0.01)
    await app.backend.says(call("steer", text="use my work email please"), LiveEvent("turn_done"))
    assert agent.steered == [] and not app.of("voice_request")
    # Nothing is passed on; the panel says the words were lost (2026-12-21), never that anything was done.
    assert [(e.fields["intent"], e.fields["done"]) for e in app.of("voice_intent")] == [("steer", False)]
    await app.session.close()


# --- P1-2: a short command stays on this machine, whatever the network or the recognizer does -----------------------

class Clock:
    def __init__(self):
        self.now = 1000.0

    def __call__(self):
        return self.now


def slow_to_connect(clock, seconds):
    class SlowOpen(FakeBackend):
        async def open(self, instructions, tools, on_event):
            clock.now += seconds  # the connection took this long, while the user said one word
            await super().open(instructions, tools, on_event)

    return SlowOpen


async def test_a_short_command_on_a_slow_connection_is_still_told_here_and_never_sent():
    clock = Clock()
    app = App(spotter=FakeSpotter("停一下"), clock=clock, backend=slow_to_connect(clock, 3.0))
    await app.voice_on()
    await app.start()
    await spoken(app)
    assert to_model(app) == []
    assert [(e.fields["intent"], e.fields["done"]) for e in app.of("voice_intent")] == [("pause", True)]
    await app.session.close()


async def test_a_broken_recognizer_sends_nothing_and_keeps_the_task_paused():
    app = App(spotter=FakeSpotter("停一下", fails=True))
    await app.voice_on()
    await app.start()
    await spoken(app)
    assert to_model(app) == []
    await asyncio.sleep(0.01)
    assert app.session._arbiter.paused  # it may have been "停": held, never let go on a failure
    await app.session.close()


# --- P2-4: the cost cap holds when the ledger cannot be written, and two bridges keep each other's lines ------------

def test_spend_the_ledger_could_not_write_still_counts(tmp_path):
    blocker = tmp_path / "not-a-folder"
    blocker.write_text("")
    ledger = Ledger(blocker / "live-voice-spend.jsonl")  # its folder cannot be made
    ledger.add(4.0)
    ledger.add(2.0)
    assert ledger.hour() == pytest.approx(6.0)
    assert ledger.last() == pytest.approx(2.0)


def test_a_line_another_bridge_adds_while_this_one_prunes_is_kept(tmp_path, monkeypatch):
    path = tmp_path / "live-voice-spend.jsonl"
    old = "".join(json.dumps({"at": 1.0, "mono": -1e9, "usd": 0.001}) + "\n" for _ in range(205))  # hours ago
    path.write_text(old)
    mine, other = Ledger(path), Ledger(path)
    real = type(path).read_text
    once = []

    def read_text(self, *a, **k):  # the other bridge writes just after this one read the file
        text = real(self, *a, **k)
        if self == path and not once:
            once.append(1)
            worker = threading.Thread(target=other.add, args=(0.25,))
            worker.start()
            worker.join(0.5)
        return text

    if Ledger.__module__ == "openskydive_bridge.speech_detect":
        # Native file calls release the GIL and do not enter Path.read_text.
        # Start both independent writers at the compaction boundary.
        start = threading.Barrier(2, timeout=2)
        writer = threading.Thread(target=lambda: (start.wait(), other.add(0.25)))
        writer.start()
        start.wait()
        mine.add(0.5)
        writer.join(2)
        assert not writer.is_alive()
    else:
        monkeypatch.setattr(type(path), "read_text", read_text)
        mine.add(0.5)
        monkeypatch.undo()
    worker_done = threading.Event()
    threading.Thread(target=lambda: (other.hour(), worker_done.set())).start()
    worker_done.wait(1)
    usd = sorted(json.loads(line)["usd"] for line in path.read_text().splitlines())
    assert usd == [0.25, 0.5]
    assert Ledger(path).hour() == pytest.approx(0.75)


# --- P2-6: voice turned off while it connects keeps no connection ----------------------------------------------------

async def test_voice_turned_off_while_the_connection_is_told_its_context_keeps_no_connection():
    gate = asyncio.Event()

    class SlowContext(FakeBackend):
        async def context(self, summary):
            await gate.wait()
            await super().context(summary)

    app = App(backend=SlowContext)
    await app.voice_on()
    await app.start()
    speaking = asyncio.create_task(app.live.speech_start())
    await asyncio.sleep(0.01)
    await app.send("set_live_voice", on=False)
    gate.set()
    await speaking
    assert app.backend.closed and app.live._backend is None
    await app.session.close()


# --- P2-3: the offline replay fails when an intent is not the one expected ------------------------------------------

def _replay():
    import importlib.util
    import sys
    from pathlib import Path

    path = Path(__file__).resolve().parents[2] / "qa" / "replay" / "live_voice.py"
    spec = importlib.util.spec_from_file_location("replay_live_voice", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _replay_args(tmp_path):
    import math
    import struct
    import wave

    names = []
    for name in ("open", "wait", "go-on", "stop"):
        path = tmp_path / f"{name}.wav"
        with wave.open(str(path), "wb") as file:
            file.setnchannels(1)
            file.setsampwidth(2)
            file.setframerate(16000)
            file.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(i / 8))) for i in range(4800)))
        names += [f"--{name}", str(path)]
    return [*names, "--fake", "--seconds-to-wait", "1", "--gap", "0.05", "--out", str(tmp_path / "out")]


def test_the_replay_passes_when_every_sentence_gets_its_intent(tmp_path, capsys):
    pytest.importorskip("PIL")
    _replay().cli(_replay_args(tmp_path))
    result = json.loads((tmp_path / "out" / "result.json").read_text())
    assert result["passed"] and result["failures"] == []
    assert [t["intent"] for t in result["turns"]] == ["start_task", "pause", "resume", "pause"]


def test_the_replay_fails_when_an_intent_is_not_the_one_expected(tmp_path, monkeypatch, capsys):
    pytest.importorskip("PIL")
    replay = _replay()
    monkeypatch.setattr(replay.ScriptedModel, "REPLIES", ["start_task", "resume", "resume", "stop"])
    with pytest.raises(SystemExit) as exited:
        replay.cli(_replay_args(tmp_path))
    assert exited.value.code == 1
    result = json.loads((tmp_path / "out" / "result.json").read_text())
    assert not result["passed"] and any("expected pause" in f for f in result["failures"])


# --- P2-5: a spoken change goes through the app, as typed words do ---------------------------------------------------

async def test_a_spoken_change_is_handed_to_the_app_and_does_not_reach_the_agent_by_itself():
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, overlay=False)
    await app.voice_on()
    await app.start()
    await app.speak("use my work email please")
    await app.backend.says(call("steer", text="use my work email please"), LiveEvent("turn_done"))
    assert agent.steered == [] and app.of("steer") == []  # nothing until the app sends the follow_up
    assert [e.fields for e in app.of("voice_steer")] == [{"task": "t1", "text": "use my work email please"}]
    await app.send("follow_up", task="t1", text="use my work email please", mode="act", steer=True)
    assert len(agent.steered) == 1 and [e.fields["state"] for e in app.of("steer")] == ["taken"]
    await app.session.close()


# === Second review of e02dc20 =========================================================================================

class Dies(FakeBackend):
    """A connection whose socket is dead from the first audio on."""

    async def audio(self, pcm):
        raise ConnectionError("gone")


class DiesAtStart(FakeBackend):
    async def speech_start(self):
        raise ConnectionError("gone")


async def _no_listening_hold(app):
    await asyncio.sleep(0.02)
    return app.session._arbiter.holder != VOICE_SOFT


# --- MUST 1: no send to a dead socket raises or leaves the speaking hold on -----------------------------------------

async def test_a_dead_socket_while_a_short_phrase_is_handed_over_raises_nothing_and_ends_the_sentence():
    # "继续" itself now lets go of the speaking hold here and is never handed over (v7 Gemini run, 2026-12-21).
    app = App(spotter=FakeSpotter("打开"), backend=Dies)  # no holding word: handed over at its end
    await app.voice_on()
    await app.start()
    await spoken(app)
    assert app.backend.closed and app.live._backend is None
    # It ends as one that got no reply. "打开" may have been "停一下" misheard as well: a sentence nothing came of keeps
    # the task paused, never goes on.
    await asyncio.sleep(0.02)
    assert app.live._turn is None
    assert app.session._arbiter.holder == "voice"
    await app.session.close()


async def test_a_dead_socket_in_a_long_sentence_with_a_holding_word_keeps_the_task_paused():
    said = "等一下不要发这封邮件先别动"
    app = App(spotter=FakeSpotter(said), backend=Dies)  # long: handed over as it is said, then the socket dies
    await app.voice_on()
    await app.start()
    await app.live.speech_start()
    for _ in range(4):  # the person is still talking after the connection died
        await app.live.audio(b"\1" * 640)
        assert app.session._arbiter.paused
    await app.live.speech_end()
    await asyncio.sleep(0.02)
    assert app.backends[0].closed
    assert app.session._arbiter.holder == "voice"  # the recognizer heard a holding word: kept paused
    await app.session.close()


async def test_a_dead_socket_in_the_middle_of_a_sentence_raises_nothing_and_lets_the_hold_go():
    app = App(backend=Dies)
    await app.voice_on()
    await app.start()
    await app.live.speech_start()
    await app.live.audio(b"\1" * 640)
    await app.live.audio(b"\1" * 640)
    await app.live.speech_end()
    assert app.backend.closed and app.live._backend is None
    assert await _no_listening_hold(app)
    await app.session.close()


async def test_a_dead_socket_when_a_sentence_starts_raises_nothing_and_lets_the_hold_go():
    app = App(backend=DiesAtStart)
    await app.voice_on()
    await app.start()
    await app.speak("open the settings please")
    assert app.backends[0].closed
    assert await _no_listening_hold(app)
    await app.session.close()


# --- SHOULD 3: a recognizer that fails after the hand-over leaves no sentence open at the model ----------------------

class FailsAtFinish(FakeSpotter):
    def finish(self):
        raise RuntimeError("broken")


async def test_a_recognizer_failing_after_the_hand_over_leaves_no_sentence_open():
    app = App(spotter=FailsAtFinish("打开设置把亮度调低一点"))  # long: handed over as it is said
    await app.voice_on()
    await app.start()
    await spoken(app)
    first = app.backends[0]
    opened = [s for s in first.sent if s[0] == "speech_start"]
    closed = [s for s in first.sent if s[0] == "speech_end"]
    assert len(opened) == 1 and (len(closed) == 1 or first.closed)
    await app.session.close()


# --- SHOULD 5: words of an ended task are not told to a later connection --------------------------------------------

async def test_a_late_end_of_a_sentence_from_an_ended_task_keeps_its_words_out_of_the_next_context():
    app = App()
    await app.voice_on()
    await app.start()
    await app.speak("my secret project name is bluebird")
    await app.send("stop", task="t1")
    await app.send("start", task="t2", text="Write the summary", mode="act")
    await app.backend.says(LiveEvent("turn_done"))  # its reply ends after the task did
    assert not any("bluebird" in line for line in app.live._lines)
    await app.session.close()


# --- MUST 2: a spoken change holds the hands until the app has sent it, and says so when it does not ----------------

async def test_a_spoken_change_keeps_the_hands_held_until_the_app_sends_it():
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, overlay_delay=0.05)
    await app.voice_on()
    await app.start()
    await app.speak("use my work email please")
    await app.backend.says(call("steer", text="use my work email please"), LiveEvent("turn_done"))
    await asyncio.gather(*app.overlay_tasks)
    assert app.overlay_saw_holder == VOICE_SOFT  # the agent did not go on with the old plan meanwhile
    assert len(agent.steered) == 1
    assert ("tool_result", "steer", "started") in app.backend.sent
    await app.session.close()


async def test_a_spoken_change_the_app_does_not_send_is_told_not_taken(monkeypatch):
    from openskydive_bridge import session as session_module

    monkeypatch.setattr(session_module, "VOICE_STEER_WAIT_S", 0.05)
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, overlay=False)
    await app.voice_on()
    await app.start()
    await app.speak("use my work email please")
    await app.backend.says(call("steer", text="use my work email please"), LiveEvent("turn_done"))
    assert agent.steered == []
    intent, held = app.of("voice_intent")
    assert intent.fields["done"] is False and "not taken" in intent.fields["note"]
    assert held.fields["intent"] == "pause" and app.session._arbiter.holder == "voice"  # P0: stays paused
    assert any(s[0] == "tool_result" and s[2].startswith("not done") for s in app.backend.sent)
    await app.session.close()


# The inbox demo, voice off: the agent must see and do exactly what it does on a bridge without cloud voice.


from openskydive_bridge.fake_agent import FakeAgent  # noqa: E402


class Recording(FakeAgent):
    def __init__(self):
        super().__init__([("Reading", "app.read()"), ("Scrolling", "app.scroll('down')")])
        self.queries = []

    async def run(self, query, conversation_id, on_event, authorize):
        self.queries.append(query)
        return await super().run(query, conversation_id, on_event, authorize)


async def _one_task(with_voice):
    agent = Recording()
    app = App(agent=agent, with_voice=with_voice, spotter=FakeSpotter(""))
    await app.send("start", task="t1", text="把收件箱里所有未读工单归档", mode="act")
    for _ in range(200):
        if app.of("done") or app.of("failed"):
            break
        await asyncio.sleep(0.01)
    await app.session.close()
    seen = [(e.type, {k: v for k, v in e.fields.items() if k not in ("ms", "t", "at", "elapsed_ms")})
            for e in app.events if e.type != "live_voice"]
    return agent.queries, seen


async def test_with_voice_off_the_agent_sees_and_does_what_it_does_without_voice():
    without = await _one_task(with_voice=False)
    off = await _one_task(with_voice=True)
    assert off[0] == without[0]  # the request: byte for byte
    assert off[1] == without[1]  # every event the app hears, in order
