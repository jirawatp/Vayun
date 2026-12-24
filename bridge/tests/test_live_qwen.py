"""Offline checks for Qwen manual turns and the workspace boundary."""
import asyncio
import base64
import json
import pytest

from openskydive_bridge.live_port import INSTRUCTIONS
from openskydive_bridge import live_qwen
from openskydive_bridge.live_qwen import QwenLive, endpoint, price
from openskydive_bridge.realtime_backend import create_backend


def test_workspace_and_selection():
    assert create_backend({}).name == "gemini"
    assert create_backend({"VAYUN_LIVE_BACKEND": "qwen"}).name == "qwen"
    with pytest.raises(ValueError):
        create_backend({"VAYUN_LIVE_BACKEND": "unknown"})
    for region in ("cn-beijing", "ap-southeast-1"):
        env = dict(DASHSCOPE_REGION=region, DASHSCOPE_WORKSPACE_ID="ws-example")
        assert endpoint(env).startswith(f"wss://ws-example.{region}.maas.aliyuncs.com/")
        with pytest.raises(ValueError):
            endpoint(dict(env, DASHSCOPE_WORKSPACE_ID="ws.example/path"))


def test_price():
    usage = dict(input_tokens=20, output_tokens=10, input_tokens_details=dict(audio_tokens=10),
                 output_tokens_details=dict(audio_tokens=5))
    assert price(usage, "cn-beijing") == pytest.approx((2.12+8.48+3.18+8.48)/1e6)
    with pytest.raises(ValueError):
        price(dict(usage, output_tokens=-1), "cn-beijing")


class Sink:
    def __init__(self):
        self.sent = []
        self.events = []

    async def send(self, raw):
        self.sent.append(json.loads(raw))

    async def close(self):
        pass

    async def emit(self, event):
        self.events.append(event)


def backend():
    q = QwenLive({"DASHSCOPE_REGION": "cn-beijing"})
    q.ws = sink = Sink()
    q.emit = sink.emit
    return q, sink


async def test_manual_buffers_and_silent_result():
    q, sink = backend()
    await q.frame(b"outside")
    await q.speech_start()
    await q.frame(b"first")
    await q.frame(b"last")
    await q.audio(bytes(640))
    assert len(sink.sent) == 1
    await q.frame(b"last")
    assert sink.sent[-1]["type"] == "input_image_buffer.append"
    await q.speech_end()
    await q.tool_result("one", "pause", "held")
    assert [m["type"] for m in sink.sent] == ["input_audio_buffer.append", "input_image_buffer.append",
                                                "input_audio_buffer.commit", "response.create", "conversation.item.create"]
    assert sink.sent[1]["image"] == "bGFzdA=="
    with pytest.raises(NotImplementedError):
        await q.task("look")


async def test_spoken_over_reply_cannot_control_next_turn():
    q, sink = backend()
    await q.speech_start()
    await q.audio(bytes(640))
    await q.speech_end()
    await q.receive(dict(type="input_audio_buffer.committed", item_id="old"))
    await q.receive(dict(type="response.created", response=dict(id="previous")))
    await q.speech_start()
    assert sink.sent[-1]["type"] == "response.cancel"
    await q.receive(dict(type="response.audio.delta", response_id="previous", delta="AAAA"))
    await q.receive(dict(type="response.function_call_arguments.done", response_id="previous",
                         arguments="{}", name="resume", call_id="old"))
    await q.receive(dict(type="response.done", response=dict(id="previous", usage=dict(input_tokens=10, output_tokens=1))))
    await q.audio(bytes(640))
    await q.speech_end()
    await q.receive(dict(type="input_audio_buffer.committed", item_id="new"))
    await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="old", transcript="resume"))
    await q.receive(dict(type="response.created", response=dict(id="current")))
    await q.receive(dict(type="response.audio.delta", response_id="previous", delta="AAAA"))
    assert [e.kind for e in sink.events if e.kind != "progress"] == ["usage", "turn_done"]


async def test_done_before_transcript_does_not_attach_old_speech_to_new_turn():
    q, sink = backend()
    for turn in ("a", "b"):
        await q.speech_start()
        await q.audio(bytes(640))
        await q.speech_end()
        await q.receive(dict(type="input_audio_buffer.committed", item_id=turn))
        await q.receive(dict(type="response.created", response=dict(id=turn)))
        if turn == "a":
            await q.receive(dict(type="response.done", response=dict(id="a")))
    for item in ("a", "b"):
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id=item, transcript=item))
    assert [e.text for e in sink.events if e.kind == "heard"] == ["b"]


async def test_continuation_after_done_and_no_cached_frame():
    q, sink = backend()
    await q.speech_start()
    await q.frame(b"revoked")
    await q.audio(bytes(640))
    await q.speech_end()
    assert not any(e["type"] == "input_image_buffer.append" for e in sink.sent)
    await q.receive(dict(type="response.created", response=dict(id="a")))
    await q.respond("one", "inspect", "finished")
    assert sink.sent[-1]["type"] == "conversation.item.create"
    await q.receive(dict(type="response.done", response=dict(id="a")))
    assert sink.sent[-1]["type"] == "response.create"
    await q.frame(b"outside")
    assert sink.sent[-1]["type"] == "response.create"


async def test_unavailable_selection_cannot_start_gemini_or_change_while_on():
    from .test_live_voice import App, FakeBackend
    app = App()
    try:
        app.live.providers = {"gemini": FakeBackend}
        await app.send("set_live_voice", on=True, voice_provider="qwen")
        assert not app.live.on and not app.backends
        await app.voice_on()
        assert app.live.provider == "gemini"
        await app.send("set_live_voice", on=True, voice_provider="qwen")
        assert app.live.provider == "gemini"
    finally:
        await app.session.close()


async def test_no_deferred_picture_survives_close():
    q, sink = backend()
    await q.speech_start()
    await q.frame(b"old")
    q.ws = None
    await q.close()
    await q.frame(b"private")
    assert not sink.sent


async def test_qwen_only_never_takes_an_implicit_gemini_request():
    from .test_live_voice import App, FakeBackend
    app = App()
    opened = []
    app.live.providers = {"qwen": lambda: opened.append("qwen") or FakeBackend()}
    try:
        for provider in ({}, {"voice_provider": "gemini"}):
            await app.send("set_live_voice", on=True, **provider)
            assert not app.live.on and not opened
        await app.send("set_live_voice", on=True, voice_provider="qwen")
        await app.live.speech_start()
        assert opened == ["qwen"]
        await app.send("set_live_voice", on=False)
        await app.send("set_live_voice", on=True)
        assert not app.live.on and opened == ["qwen"]
    finally:
        await app.session.close()


async def test_task_state_is_sampled_for_each_reply_even_after_cancel():
    q, sink = backend()
    q._instructions = "Original rules."
    q.bind_task_state(lambda: running)
    await q.context("untrusted history")
    await q.note("untrusted UI")
    for n, running in enumerate((False, True, False)):
        await q.speech_start()
        if n:
            await q.receive(dict(type="response.done", response=dict(id=str(n-1))))
        await q.audio(bytes(640))
        await q.speech_end()
        update = next(m for m in reversed(sink.sent) if m["type"] == "session.update")
        create = sink.sent[-1]
        assert create["type"] == "response.create"
        assert update["type"] == "session.update"
        rules = update["session"]["instructions"]
        assert rules.startswith("Original rules.") and "untrusted" not in rules
        assert rules.endswith("state: running" if running else "state: idle")
        await q.receive(dict(type="response.created", response=dict(id=str(n))))
    assert sum(m["type"] == "response.cancel" for m in sink.sent) == 2


async def test_running_at_open_and_tools_before_audio(monkeypatch):
    from openskydive_bridge.live_port import INSTRUCTIONS, INTENT_TOOL

    class Peer(Sink):
        async def recv(self):
            return json.dumps({"type": "session.updated", "session": self.sent[-1]["session"]})

        def __aiter__(self):
            return self

        async def __anext__(self):
            await asyncio.Event().wait()

        async def close(self):
            pass

    peer = Peer()
    q = QwenLive({})

    async def connect():
        return peer

    monkeypatch.setattr(q, "_connect", connect)
    running = True
    q.bind_task_state(lambda: running)
    await q.open(INSTRUCTIONS, (INTENT_TOOL,), peer.emit)
    try:
        for i, running in enumerate((True, False, True)):
            await q.speech_start()
            await q.audio(bytes(640))
            assert peer.sent[-1]["type"] == "input_audio_buffer.append"
            update = next(m["session"] for m in reversed(peer.sent) if m["type"] == "session.update")
            names = {t["function"]["name"] for t in update["tools"]}
            assert names == {"intent"}  # the one tool in every state; the state names the kinds that apply
            # While a task runs, a new request is kind request too: it waits for the task to end (user's decision,
            # 2026-12-21).
            assert ("Kinds that apply now: request, change, stop, pause, resume, cancel_queued, question, chat, ack,"
                    " unclear." if running else
                    "Kinds that apply now: request, question, chat, ack, unclear.") in update["instructions"]
            assert update["instructions"].endswith("state: running" if running else "state: idle")
            await q.speech_end()
            await q.receive(dict(type="response.created", response=dict(id=str(i))))
            await q.receive(dict(type="response.done", response=dict(id=str(i))))
    finally:
        await q.close()


async def test_slow_provider_cannot_delay_local_privacy_shutdown():
    class SlowPeer:
        def __init__(self):
            self.transport = self
            self.aborted = False

        def abort(self):
            self.aborted = True

        async def close(self):
            await asyncio.sleep(2.88)

    q, sink = backend()
    q.ws = peer = SlowPeer()
    await asyncio.wait_for(q.close(), 0.45)
    assert peer.aborted and q.ws is None and q.emit is None


class Offline(QwenLive):
    async def open(self, instructions, tools, on_event):
        self.emit = on_event
        self.ws = Sink()


@pytest.mark.parametrize("words", ["停一下", "请停一下", "stop for a moment"])  # HOLD: at most four syllables
async def test_padding_does_not_send_a_local_pause_to_qwen(words):
    from .test_live_voice import App
    from .test_local_words import FakeSpotter
    from openskydive_bridge.speech_detect import SpeechDetector

    app = App(detector=SpeechDetector(), spotter=FakeSpotter(words))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        quiet, voice = bytes(640), b"\x00\x20" * 320
        # 1.5 s from first to last sound, including a 300 ms pause between words.
        for block in [quiet] * 20 + [voice] * 30 + [quiet] * 15 + [voice] * 30 + [quiet] * 25:
            await app.live.listen(block)
        assert q.ws.sent == []
        assert app.session._arbiter.holder == "voice"
        assert len(app.of("voice_intent")) == 1
    finally:
        await app.session.close()


async def test_a_polite_pause_followed_by_a_correction_is_one_utterance():
    from .test_live_voice import App
    from .test_local_words import FakeSpotter
    from openskydive_bridge.speech_detect import SpeechDetector

    spotter = FakeSpotter("请停一下改成第二行", partial="请停一下")
    app = App(detector=SpeechDetector(), spotter=spotter)
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        quiet, voice = bytes(640), b"\x00\x20" * 320
        prefix = [voice] * 25 + [quiet] * 24  # 480 ms, just short of an end
        for block in prefix:
            await app.live.listen(block)
        assert not q.ws.sent and not app.of("voice_intent")
        spotter.partial = spotter.final
        for block in [voice] * 15 + [quiet] * 25:
            await app.live.listen(block)
        assert sum(m["type"] == "input_audio_buffer.commit" for m in q.ws.sent) == 1
        audio = b"".join(base64.b64decode(m["audio"]) for m in q.ws.sent if "audio" in m)
        assert audio.startswith(b"".join(prefix) + voice * 15)
    finally:
        await app.session.close()


@pytest.mark.parametrize("mid_sentence", [False, True])
async def test_qwen_batches_only_audio_already_waiting_for_the_local_command_check(mid_sentence):
    from .test_live_voice import App
    from .test_local_words import FakeSpotter

    spotter = FakeSpotter("改成第二行", partial="改成")
    app = App(spotter=spotter)
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    parts = [bytes([n]) * 640 for n in range(53)]
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.live.speech_start()
        for piece in parts:
            await app.live.audio(piece)
        assert q.ws.sent == []
        if mid_sentence:
            spotter.partial = spotter.final = "改成第二行再保存"
            parts.extend([b"x" * 640, b"y" * 640])
            await app.live.audio(parts[-2])
            await app.live.audio(parts[-1])
            assert base64.b64decode(q.ws.sent[-1]["audio"]) == parts[-1]
        await app.live.speech_end()
        assert [m["type"] for m in q.ws.sent[-2:]] == ["input_audio_buffer.commit", "response.create"]
        chunks = [base64.b64decode(m["audio"]) for m in q.ws.sent if m["type"] == "input_audio_buffer.append"]
        assert b"".join(chunks) == b"".join(parts)
        assert all(len(chunk) <= 6400 for chunk in chunks)
        assert len(chunks) == (7 if mid_sentence else 6)
    finally:
        await app.session.close()


@pytest.mark.parametrize("failure", ["blocked", "disconnected"])
async def test_local_pause_cuts_qwen_at_onset_even_when_cancel_cannot_finish(failure):
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    cancelling = asyncio.Event()
    closed = asyncio.Event()

    class InterruptedPeer(Sink):
        async def send(self, raw):
            await super().send(raw)
            if self.sent[-1]["type"] == "response.cancel":
                cancelling.set()
                try:
                    if failure == "disconnected":
                        raise ConnectionError("offline")
                    await asyncio.Future()
                finally:
                    closed.set()

    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    spotter = FakeSpotter("说一下当前进度")
    app = App(agent, spotter=spotter)
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="old")))
        audio = dict(type="response.audio.delta", response_id="old", delta="AQA=")
        await q.receive(audio)
        assert len(app.of("voice_audio")) == 1
        q.ws = sink = InterruptedPeer()
        spotter.final = spotter.partial = "停一下"
        cuts = len(app.of("voice_cut"))
        await asyncio.wait_for(app.live.speech_start(), 0.5)
        assert app.session._arbiter.paused and len(app.of("voice_cut")) > cuts
        await asyncio.wait_for(cancelling.wait(), 0.5)
        if failure == "blocked":
            assert not closed.is_set()
        else:
            assert q.ws is None
        await q.receive(audio)
        await q.receive(dict(type="response.function_call_arguments.done", response_id="old",
                             name="resume", call_id="late", arguments="{}"))
        await app.live.audio(bytes(640))
        await app.live.speech_end()
        assert app.session._arbiter.holder == "voice"
        assert len(app.of("voice_audio")) == 1
        assert [m["type"] for m in sink.sent] == ["response.cancel"]
        await app.send("set_live_voice", on=False)
        assert closed.is_set() and not q.pending
    finally:
        await app.session.close()


@pytest.mark.parametrize("finished", [False, True])
async def test_early_cut_never_cancels_the_next_utterance(finished):
    q, sink = backend()
    await q.speech_start()
    await q.audio(bytes(640))
    await q.speech_end()
    await q.receive(dict(type="response.created", response=dict(id="old")))
    await q.receive(dict(type="response.audio.delta", response_id="old", delta="AQA="))
    q.interrupt_playback()
    q.interrupt_playback()
    if finished:
        # The reply ended before the background cancel got a chance to send.
        await q.receive(dict(type="response.done", response=dict(id="old")))
    await q.speech_start()
    await q.audio(bytes(640))
    assert sink.sent[-1]["type"] == "input_audio_buffer.append"
    assert sum(m["type"] == "response.cancel" for m in sink.sent) == (0 if finished else 1)


@pytest.mark.parametrize("transcript_first", [False, True])
async def test_spoken_correction_reaches_the_task_once_even_if_cancel_finishes_late(transcript_first):
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    change = "改成第二行"
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(change))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a",
                             transcript="嗯"))  # words: a sentence with none would keep the task paused (P0)
        await q.receive(dict(type="response.created", response=dict(id="old")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="old", name="intent",
                             call_id="ack", arguments=json.dumps({"kind": "ack", "evidence": "嗯"})))
        await app.speak()
        done = dict(type="response.done", response=dict(id="old", usage=dict(input_tokens=2, output_tokens=1)))
        transcript = dict(type="conversation.item.input_audio_transcription.completed", item_id="b", transcript=change)
        if not transcript_first:
            await q.receive(done)
        await q.receive(dict(type="input_audio_buffer.committed", item_id="b"))
        await q.receive(transcript)
        if transcript_first:
            assert app.live._turn.heard == [] and app.session._arbiter.paused
            await q.receive(done)
        assert app.live._turn.heard == [change]
        await q.receive(transcript)  # a repeated completion must not double the words
        await q.receive(dict(type="response.created", response=dict(id="new")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="new",
                             name="steer", call_id="edit", arguments=json.dumps({"text": change})))
        await q.receive(dict(type="response.done", response=dict(id="new", usage=dict(input_tokens=2, output_tokens=1))))
        assert agent.steered == [change]
        assert not app.session._arbiter.paused
    finally:
        await app.session.close()


@pytest.mark.parametrize("tool_first", [False, True])
async def test_two_follow_up_changes_reach_the_running_task_once_in_either_order(tool_first):
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    changes = ["是蓝星，星星的星", "文件在下载目录里"]
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    spotter = FakeSpotter()
    app = App(agent, spotter=spotter)
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        for n, change in enumerate(changes):
            spotter.partial = spotter.final = change
            await app.speak()
            await q.receive(dict(type="input_audio_buffer.committed", item_id=f"item{n}"))
            await q.receive(dict(type="response.created", response=dict(id=f"reply{n}")))
            call = dict(type="response.function_call_arguments.done", response_id=f"reply{n}", name="steer",
                        call_id=f"edit{n}", arguments=json.dumps({"text": change}))
            heard = dict(type="conversation.item.input_audio_transcription.completed", item_id=f"item{n}",
                         transcript=change)
            if tool_first:
                await q.receive(call)
                await q.receive(call)
                await q.receive(dict(call, call_id=f"extra{n}", name="resume", arguments="{}"))
                assert not app.of("voice_request") and len(app.of("voice_intent")) == n
                await q.receive(dict(heard, item_id="unrelated"))
                assert agent.steered == changes[:n] and app.session._arbiter.paused
            await q.receive(heard)
            await q.receive(heard)
            if not tool_first:
                await q.receive(call)
            await q.receive(call)  # a retransmission after the answer must not get a second result
            await q.receive(dict(type="response.done", response=dict(id=f"reply{n}")))
            assert agent.steered == changes[:n + 1]
        assert [e.fields["text"] for e in app.of("voice_steer")] == changes
        results = [m["item"] for m in q.ws.sent if m["type"] == "conversation.item.create"
                   and m["item"]["type"] == "function_call_output"]
        assert [r["call_id"] for r in results if r["output"] == "started"] == ["edit0", "edit1"]
        assert len(results) == (4 if tool_first else 2)
        assert not app.session._arbiter.paused
    finally:
        await app.session.close()


@pytest.mark.parametrize("case", ["missing", "different", "interrupted", "changed_task", "closed"])
async def test_early_change_still_needs_words_and_a_current_task(case):
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    change = "文件在下载目录里"
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(change))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="current")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="current", name="steer",
                             call_id="edit", arguments=json.dumps({"text": change})))
        assert not app.of("voice_intent")
        done = dict(type="response.done", response=dict(id="current"))
        if case == "missing":
            await q.receive(done)
            steer = [e for e in app.of("voice_intent") if e.fields["intent"] == "steer"]
            assert not steer[-1].fields["done"]
        elif case == "interrupted":
            await app.speak()
        elif case == "changed_task":
            app.live.forget()
        elif case == "closed":
            await app.send("set_live_voice", on=False)
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a",
                             transcript="换成别的文件" if case == "different" else change))
        await q.receive(done)
        if case == "different":  # the transcript is what goes on, whatever the model wrote (2026-12-21)
            assert [e.fields["text"] for e in app.of("voice_steer")] == ["换成别的文件"]
        else:
            assert not agent.steered and not app.of("voice_steer")
    finally:
        await app.session.close()


async def test_another_interruption_discards_the_buffered_correction():
    q, sink = backend()
    for item in ("first", "second", "third"):
        await q.speech_start()
        await q.audio(bytes(640))
        await q.speech_end()
        await q.receive(dict(type="input_audio_buffer.committed", item_id=item))
        if item == "first":
            await q.receive(dict(type="response.created", response=dict(id=item)))
        else:
            await q.receive(dict(type="conversation.item.input_audio_transcription.completed",
                                 item_id=item, transcript=item))
    await q.receive(dict(type="response.done", response=dict(id="first")))
    await q.receive(dict(type="response.created", response=dict(id="second")))
    await q.receive(dict(type="response.done", response=dict(id="second")))
    assert [event.text for event in sink.events if event.kind == "heard"] == ["third"]


async def test_old_transcript_during_local_command_detection_cannot_join_new_turn():
    from .test_live_voice import App
    from .test_local_words import FakeSpotter

    app = App(spotter=FakeSpotter("read the first row"))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.send("set_live_voice", on=True, voice_provider="qwen")
        await app.live._loading
        await app.start()
        await app.live.speech_start()
        await app.live.audio(bytes(640))
        await app.live.speech_end()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="old"))
        await q.receive(dict(type="response.created", response=dict(id="old")))
        await app.live.speech_start()
        assert app.live._turn.local
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed",
                             item_id="old", transcript="old speech"))
        assert app.live._turn.heard == []
        await app.live.audio(bytes(640))
        await app.live.speech_end()
        await q.receive(dict(type="response.done", response=dict(id="old", usage=dict(input_tokens=2, output_tokens=1))))
        await q.receive(dict(type="input_audio_buffer.committed", item_id="new"))
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed",
                             item_id="new", transcript="new speech"))
        assert app.live._turn.heard == ["new speech"]
        await app.send("private_mode", on=True)
        assert not app.live.on and q.ws is None and not q.pending
        await q.receive(dict(type="response.function_call_arguments.done", response_id="old",
                             arguments="{}", name="resume", call_id="late"))
        assert not any(e.type == "voice_intent" for e in app.events)
    finally:
        await app.session.close()


async def test_a_task_voice_paused_is_told_so_and_continue_means_resume():
    # 2026-12-20, GPU run: after "等一下" (held here) the model was told "running", took "好了，继续吧" as "go on talking"
    # and called nothing. Paused, it is told so, and that "继续" is a resume.
    q, sink = backend()
    from openskydive_bridge.live_port import TOOLS
    q._instructions, q._tools = "Original rules.", TOOLS
    held = False
    q.bind_task_state(lambda: True, lambda: held)
    for n, held in enumerate((False, True)):
        await q.speech_start()
        if n:
            await q.receive(dict(type="response.done", response=dict(id=str(n - 1))))
        await q.audio(bytes(640))
        await q.speech_end()
        update = next(m for m in reversed(sink.sent) if m["type"] == "session.update")
        rules = update["session"]["instructions"]
        names = {t["function"]["name"] for t in update["session"]["tools"]}
        assert "resume" in names
        assert "file location" in rules and "name or spelling" in rules
        if held:
            assert "state: paused" in rules and "call intent with kind resume, with their words as evidence" in rules
        else:
            assert rules.endswith("state: running")
        await q.receive(dict(type="response.created", response=dict(id=str(n))))


def test_after_the_question_the_model_is_told_an_answer_is_the_change():
    from openskydive_bridge.live_port import TOOLS
    q, _ = backend()
    q._instructions, q._tools = "Original rules.", TOOLS
    asked = True
    q.bind_task_state(lambda: True, lambda: True, lambda: asked)
    rules = q._settings(q._state())["instructions"]
    assert "state: paused" in rules and "call intent with kind change, with their words as evidence" in rules
    asked = False
    assert "which thing they meant" not in q._settings(q._state())["instructions"]
    q.bind_task_state(lambda: False, None, lambda: True)
    assert "call intent with kind request, with their words as evidence" in q._settings(q._state())["instructions"]


def test_every_task_state_tells_the_model_to_act_first_and_say_no_confirmation():
    # User's decision, 2026-12-21: full duplex passes commands on at once; the model speaks only to ask, to answer a
    # question, or to give a result. The rules for go on and for the answer to a question stay with it.
    q = QwenLive({})
    q._instructions = INSTRUCTIONS
    state = {"running": False, "paused": False, "asked": False}
    q.bind_task_state(lambda: state["running"], lambda: state["paused"], lambda: state["asked"])
    for running, paused, asked in ((False, False, False), (True, False, False), (True, True, False), (True, True, True)):
        state.update(running=running, paused=paused, asked=asked)
        rules = q._settings(q._state())["instructions"]
        assert "call intent first" in rules and "no confirmation" in rules, (running, paused, asked)
        if paused:
            assert "call intent with kind resume" in rules
        if asked:
            assert "call intent with kind change, with their words as evidence" in rules


@pytest.mark.parametrize("name", ["start_task", "resume"])
async def test_a_start_or_resume_that_beats_the_transcript_waits_for_the_words(name):
    # GPU box, 2026-12-21: a start_task 1 s before its transcript was dropped as "didn't catch" (1 of 8 starts).
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    # The resume is longer than a short command, so this machine does not decide it before the model hears it.
    words = "打开计算器算一下三加五" if name == "start_task" else "好了，继续吧，接着把表格填完"
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(words))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        if name == "resume":
            await app.start()
            from openskydive_bridge.arbiter import voice_pause
            app.session._arbiter.signal(voice_pause(), running=True)  # paused by voice: a spoken resume may undo it
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="r")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="r", name=name, call_id="c",
                             arguments=json.dumps({"text": words} if name == "start_task" else {})))
        assert not app.of("voice_intent")  # held for the words, not judged without them
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a", transcript=words))
        await q.receive(dict(type="response.done", response=dict(id="r")))
        intent = app.of("voice_intent")[-1].fields
        assert intent["intent"] == name and intent["heard"] == words  # resume: decided by the words, once they came
        if name == "start_task":
            assert intent["done"] and app.of("voice_request")[-1].fields["submit"]
    finally:
        await app.session.close()


async def test_the_ears_resume_with_the_users_words_goes_on():
    # RFC v2 (the user's decision, 2026-12-21): the transcript alone never goes on; the ear's intent quoting it does.
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter
    from openskydive_bridge.arbiter import voice_pause

    words = "好了，继续吧，接着把表格填完"  # longer than a command: it goes to the model, not decided on this machine
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(words))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        app.session._arbiter.signal(voice_pause(), running=True)
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="r")))
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a", transcript=words))
        assert app.session._arbiter.paused  # the words alone go on with nothing
        await q.receive(dict(type="response.function_call_arguments.done", response_id="r", name="intent", call_id="c",
                             arguments='{"kind": "resume", "evidence": "好了，继续吧，接着把表格填完"}'))
        await q.receive(dict(type="response.done", response=dict(id="r")))
        outputs = [m["item"]["output"] for m in q.ws.sent if m["type"] == "conversation.item.create"
                   and m["item"]["type"] == "function_call_output"]
        assert outputs == ["done"] and not app.session._arbiter.paused
        assert [e.fields["intent"] for e in app.of("voice_intent")] == ["resume"]
    finally:
        await app.session.close()


def test_the_answer_kind_and_its_rule_come_only_while_a_question_is_on_screen():
    from openskydive_bridge.live_port import INTENT_TOOL
    q, _ = backend()
    q._instructions, q._tools = "Original rules.", (INTENT_TOOL,)
    q.bind_task_state(lambda: True, lambda: False)
    asked = None
    q.bind_question(lambda: asked)
    settings = q._settings(q._state())
    assert {t["function"]["name"] for t in settings["tools"]} == {"intent"}
    assert "answer," not in settings["instructions"].split("Kinds that apply now: ")[1]
    assert "allow its next step" not in settings["instructions"]
    asked = ("c1", "")
    settings = q._settings(q._state())
    assert "request, change, answer, stop" in settings["instructions"].split("Kinds that apply now: ")[1]
    assert "allow its next step" in settings["instructions"] and "kind answer with answer deny" in settings["instructions"]
    assert "evidence is the user's whole answer" in settings["instructions"]
    # The user's decision (2026-12-22): on an open card a plain yes, "好" and "OK" too, allows; a bare "嗯" does not.
    text = settings["instructions"]
    assert 'A yes ("好", "好的", "行", "OK", "可以", "允许", "确认", "yes", "go ahead") is kind answer with answer allow' in text
    assert 'A bare "嗯" is kind ack' in text and "is kind ack, not an answer" not in text
    q.bind_task_state(lambda: False)  # no task, no question to answer
    assert "answer," not in q._settings(q._state())["instructions"].split("Kinds that apply now: ")[1]


async def test_the_question_words_are_told_once_as_status_before_a_sentence():
    from openskydive_bridge.live_qwen import QUESTION_NOTE
    q, sink = backend()
    q.bind_task_state(lambda: True)
    q.bind_question(lambda: ("c1", "Send the reply?"))
    for _ in range(2):
        await q.speech_start()
        q.speaking = False
    notes = [m for m in sink.sent if m["type"] == "conversation.item.create"]
    assert [n["item"]["content"][0]["text"] for n in notes] == [QUESTION_NOTE + "Send the reply?"]


def test_with_approving_by_voice_off_a_card_on_screen_is_told_so_a_yes_is_no_stop():
    # 2026-12-21, real Qwen: with the switch off, "可以" at an open card made the model call stop, and the task ended.
    from openskydive_bridge.live_port import TOOLS
    q, _ = backend()
    q._instructions, q._tools = "Original rules.", TOOLS
    q.bind_task_state(lambda: True, lambda: False)
    card = False
    q.bind_card(lambda: card)
    assert "click Allow" not in q._settings(q._state())["instructions"]
    card = True
    rules = q._settings(q._state())["instructions"]
    assert "it is not a stop" in rules and "click Allow on the screen" in rules
    assert "answer" not in {t["function"]["name"] for t in q._settings(q._state())["tools"]}
    q.bind_question(lambda: ("c1", ""))  # with the switch on, the answer rule takes its place
    assert "+card" not in q._state() and "it is not a stop" not in q._settings(q._state())["instructions"]


async def test_a_held_stop_from_a_reply_cut_by_new_speech_still_holds_the_task():
    # Review, 2026-12-21: pause and stop now wait for the transcript; a cut reply must not lose them (it may only hold).
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter

    words = "算了这个任务先不要做下去了"  # no exact stop sentence: the model's stop holds
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(words))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="r")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="r", name="stop", call_id="c",
                             arguments="{}"))
        await q.speech_start()  # the user speaks again: the reply is cut before its transcript came
        await q.receive(dict(type="response.done", response=dict(id="r")))
        assert app.session._running() and app.session._arbiter.holder == "voice"
        assert any(e.fields["intent"] == "pause" and e.fields["done"] for e in app.of("voice_intent"))
    finally:
        await app.session.close()


async def test_the_model_taking_in_speech_and_having_all_of_it_is_reported_as_progress():
    q, sink = backend()
    await q.speech_start()
    await q.audio(bytes(640))
    # Heard while the sentence is still being said: nothing is owed a reply yet.
    await q.receive(dict(type="conversation.item.input_audio_transcription.delta", item_id="a", delta="打开"))
    await q.speech_end()
    await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
    assert [(e.kind, e.text) for e in sink.events] == [("progress", "hearing"), ("progress", "committed")]
    assert q.reports_committed


def test_speech_waiting_in_this_process_is_measured_in_seconds():
    class Transport:
        def get_write_buffer_size(self):
            return int(2.5 * live_qwen.AUDIO_SENT_BYTES_PER_S)

    q, sink = backend()
    assert q.send_backlog_s() == 0.0  # no transport: nothing can be told
    sink.transport = Transport()
    assert q.send_backlog_s() == pytest.approx(2.5, abs=0.01)


async def test_a_burst_of_speech_and_a_picture_never_waits_on_the_network(monkeypatch):
    # A send that waits on a slow line stalls the mic pump: 1 s of it turned voice off on 2026-12-21 ("Voice input
    # fell behind"). The hand-over burst (about 2 s of audio and a 50 KB picture, ~150 KB) must fit the write limit.
    import websockets

    seen = {}

    class Transport:
        def get_extra_info(self, name):
            return None

    class Ws:
        transport = Transport()

    async def connect(url, **kwargs):
        seen.update(kwargs)
        return Ws()

    monkeypatch.setattr(websockets, "connect", connect)
    q = QwenLive({"DASHSCOPE_API_KEY": "test", "DASHSCOPE_REGION": "cn-beijing",
                  "VAYUN_QWEN_URL": "ws://127.0.0.1:18611/api-ws/v1/realtime?model=m"})
    await q._connect()
    assert seen["write_limit"] >= 5 * 150_000


@pytest.mark.parametrize("final_empty", [True, False])
async def test_qwen_a_final_empty_transcript_is_no_speech_and_a_missing_one_holds(final_empty):
    # P0 refinement (2026-12-21): a sentence with no words lets the task go on only on the ear's positive word that
    # there was no speech: Qwen's final transcript of the item, empty. No transcript at all is a lost command.
    from .test_live_voice import App, SLOW, Steerable
    agent = Steerable([("Reading", "app.read()")] * 30, step_delay=SLOW)
    app = App(agent)
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.start()
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        if final_empty:
            await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a",
                                 transcript=""))
        await q.receive(dict(type="response.created", response=dict(id="r")))
        await q.receive(dict(type="response.done", response=dict(id="r", usage=dict(input_tokens=2, output_tokens=1))))
        await asyncio.sleep(0.02)
        paused = app.session._arbiter.paused and app.session._arbiter.holder == "voice"
        assert paused is (not final_empty)
    finally:
        await app.session.close()


@pytest.mark.parametrize("kind", ["request", "resume"])
async def test_the_ears_intent_that_beats_the_transcript_waits_for_the_words(kind):
    # Found comparing #278 (2026-12-21): the hold-for-words list named the old tools only, so an intent call that
    # came before its transcript was judged with no words: not grounded, and the user had to say it again.
    from .test_live_voice import App, SLOW, Steerable
    from .test_local_words import FakeSpotter
    from openskydive_bridge.arbiter import voice_pause

    words = "打开计算器算一下三加五" if kind == "request" else "好了，继续吧，接着把表格填完"
    agent = Steerable([("Reading", "app.read()")] * 3, step_delay=SLOW)
    app = App(agent, spotter=FakeSpotter(words))
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        if kind == "resume":
            await app.start()
            app.session._arbiter.signal(voice_pause(), running=True)
        await app.speak()
        await q.receive(dict(type="input_audio_buffer.committed", item_id="a"))
        await q.receive(dict(type="response.created", response=dict(id="r")))
        await q.receive(dict(type="response.function_call_arguments.done", response_id="r", name="intent",
                             call_id="c", arguments=json.dumps({"kind": kind, "evidence": words})))
        assert not app.of("voice_intent")  # held for the words, not judged without them
        await q.receive(dict(type="conversation.item.input_audio_transcription.completed", item_id="a", transcript=words))
        await q.receive(dict(type="response.done", response=dict(id="r")))
        if kind == "request":
            assert app.of("voice_request")[-1].fields["text"] == words
        else:
            assert not app.session._arbiter.paused
    finally:
        await app.session.close()
