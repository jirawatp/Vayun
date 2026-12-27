"""Interruptions and short acknowledgements, with synthetic PCM and no external services."""
import base64

import pytest

from openskydive_bridge.live_port import LiveEvent
from openskydive_bridge.speech_detect import SpeechDetector
from .test_gpt_live_preview import LOUD, OLD, QUIET, setup, until
from .test_live_qwen import Offline
from .test_live_voice import App, call
from .test_local_words import FakeSpotter, to_model


def played(events):
    return [base64.b64decode(e.fields["pcm"]) for e in events if e.type == "voice_audio"]


@pytest.mark.parametrize("reply", ["嗯嗯", "好的", "哦，好的。", "Mm-hmm.", "uh huh"])
async def test_acknowledgement_keeps_audio_only_and_never_opens_a_new_turn(reply):
    spotter = FakeSpotter("说一下今天的安排")
    app = App(spotter=spotter, detector=SpeechDetector())
    try:
        await app.voice_on()
        await app.speak()
        await app.backend.says(LiveEvent("audio", data=OLD))
        sent = to_model(app)
        cuts = len(app.of("voice_cut"))
        spotter.final, spotter.partial = reply, ""
        for block in [LOUD] * 4:
            await app.live.listen(block)
        await app.backend.says(LiveEvent("audio", data=OLD))
        for block in [QUIET] * 25:
            await app.live.listen(block)
        await app.backend.says(LiveEvent("audio", data=OLD), call("start_task", text="Open the calculator"))
        assert to_model(app) == sent
        assert len(app.of("voice_cut")) == cuts
        first, soft, last = played(app.events)
        assert first == last == OLD and 0 < int.from_bytes(soft[:2], "little") < 16384
        assert not app.of("voice_request") and not app.live._turn
    finally:
        await app.session.close()


# RFC v2: a holding word, speech with no words heard, or speech of 0.6 s or more cuts the reply ("嗯？" under 0.6 s
# does not: by its length it is an ack).
@pytest.mark.parametrize("words, blocks", [("嗯，停一下", 4), ("no, wait", 4), ("", 4), ("嗯，换成上个月的记录", 40)])
async def test_uncertain_speech_or_a_correction_still_cuts_the_old_reply(words, blocks):
    spotter = FakeSpotter("说一下今天的安排")
    app = App(spotter=spotter, detector=SpeechDetector())
    try:
        await app.voice_on()
        await app.start()
        await app.speak()
        await app.backend.says(LiveEvent("audio", data=OLD))
        cuts = len(app.of("voice_cut"))
        spotter.final, spotter.partial = words, "嗯"
        for block in [LOUD] * blocks + [QUIET] * 25:
            await app.live.listen(block)
        assert app.session._arbiter.paused
        assert len(app.of("voice_cut")) == cuts + 1
        await app.backend.says(LiveEvent("audio", data=OLD))
        assert played(app.events) == [OLD]
    finally:
        await app.session.close()


async def test_preview_listens_through_a_backchannel_but_still_holds_the_desktop():
    voice, peer, events, pauses = setup()
    voice._spotter = FakeSpotter("嗯嗯", partial="嗯")
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=OLD))
        frames = [LOUD] * 5 + [QUIET] * 15
        for frame in frames:
            voice.feed(frame)
        await until(lambda: len(peer.uplink) == len(frames))
        assert peer.uplink == frames and pauses == [1]
        assert not peer.muted and not any(e.type == "voice_cut" for e in events)
        await peer.emit(LiveEvent("audio", data=OLD))
        assert played(events) == [OLD, OLD]
        voice._spotter = FakeSpotter("停一下")
        for frame in [LOUD] * 3:
            voice.feed(frame)
        await until(lambda: len(peer.uplink) == len(frames) + 3)
        assert peer.muted and pauses == [1, 1]
        assert [e.type for e in events].count("voice_cut") == 1
    finally:
        await voice.turn_off()


@pytest.mark.parametrize("words,level,blocks,cut", [("", 520, 3, False), ("停", 520, 3, True),
                                                    ("", 520, 12, True), ("", 16384, 3, True)])
async def test_preview_ignores_only_brief_faint_unrecognized_noise(words, level, blocks, cut):
    voice, peer, events, pauses = setup()
    voice._spotter = FakeSpotter(words)
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=OLD))
        frames = [level.to_bytes(2, "little") * 320] * blocks + [QUIET] * 15
        for block in frames:
            voice.feed(block)
        await until(lambda: len(peer.uplink) == len(frames))
        assert peer.uplink == frames and pauses == [1]
        assert [e.type for e in events].count("voice_cut") == int(cut)
    finally:
        await voice.turn_off()


async def test_qwen_keeps_the_same_reply_through_an_ack_then_cancels_on_stop():
    spotter = FakeSpotter("说一下今天的安排")
    app = App(spotter=spotter, detector=SpeechDetector())
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen")
        await app.speak()
        await q.receive(dict(type="response.created", response=dict(id="old")))
        audio = dict(type="response.audio.delta", response_id="old", delta=base64.b64encode(OLD).decode())
        await q.receive(audio)
        q.ws.sent.clear()
        spotter.final, spotter.partial = "嗯嗯", "嗯"
        for frame in [LOUD] * 5 + [QUIET] * 25:
            await app.live.listen(frame)
        await q.receive(audio)
        assert not q.ws.sent and played(app.events) == [OLD, OLD]
        spotter.final = spotter.partial = "停一下"
        for frame in [LOUD] * 2:
            await app.live.listen(frame)
        await until(lambda: q.ws.sent)
        assert [m["type"] for m in q.ws.sent] == ["response.cancel"]
        await q.receive(audio)
        assert played(app.events) == [OLD, OLD]
    finally:
        await app.session.close()


@pytest.mark.parametrize("ended", [False, True])
async def test_old_speech_cannot_cancel_a_task_during_or_after_an_ack(ended):
    spotter = FakeSpotter("说一下今天的安排")
    app = App(spotter=spotter, detector=SpeechDetector())
    try:
        await app.voice_on()
        await app.start()
        await app.speak()
        await app.backend.says(LiveEvent("audio", data=OLD))
        spotter.final = spotter.partial = "嗯嗯"
        for block in [LOUD] * 4 + [QUIET] * (25 if ended else 0):
            await app.live.listen(block)
        await app.backend.says(call("stop"))
        # Held while the backchannel is said; once it ended the task goes on as before it (2026-12-21). Never stopped.
        assert app.session._arbiter.paused is not ended and app.session._running()
        assert not any(e.fields["intent"] == "stop" for e in app.of("voice_intent"))
    finally:
        await app.session.close()


async def test_preview_silent_track_cannot_start_a_probe_and_close_forgets_it():
    voice, peer, events, _ = setup()
    voice._spotter = FakeSpotter("嗯嗯")
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=bytes(960)))
        for block in [LOUD] * 3 + [QUIET] * 15:
            voice.feed(block)
        await until(lambda: len(peer.uplink) == 18)
        assert [e.type for e in events].count("voice_cut") == 1
        await peer.emit(LiveEvent("audio", data=OLD))
        voice.feed(LOUD)
        voice.feed(LOUD)
        await until(lambda: len(peer.uplink) == 20)
        assert voice._overlap.checking
    finally:
        await voice.turn_off()
    assert not voice._overlap.checking


async def test_empty_partial_cannot_keep_playing_indefinitely():
    voice, peer, events, _ = setup()
    voice._spotter = FakeSpotter("停", partial="")
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=OLD))
        for _ in range(45):
            voice.feed(LOUD)
        await until(lambda: len(peer.uplink) == 45)
        assert peer.muted and [e.type for e in events].count("voice_cut") == 1
    finally:
        await voice.turn_off()


@pytest.mark.parametrize("delay,blocks", [(0, 25), (0.5, 12)])  # under 0.6 s: an ack by its length (RFC v2)
async def test_a_late_local_ack_never_sends_a_turn_or_its_screen(delay, blocks):
    now = [1.0]
    spotter = FakeSpotter("说一下今天的安排")
    app = App(spotter=spotter, clock=lambda: now[0], detector=SpeechDetector())
    q = Offline({"DASHSCOPE_REGION": "cn-beijing"})
    app.live.providers = {"qwen": lambda: q}
    try:
        await app.voice_on(voice_provider="qwen", voice_screen_idle=True)
        await app.speak()
        await q.receive(dict(type="response.created", response=dict(id="old")))
        for _ in range(6):
            await q.receive(dict(type="response.audio.delta", response_id="old",
                                 delta=base64.b64encode(OLD * 10).decode()))
        q.ws.sent.clear()
        now[0] += delay
        spotter.final, spotter.partial = "嗯嗯", ""
        for frame in [LOUD] * blocks + [QUIET] * 25:
            await app.live.listen(frame)
        assert all(m["type"] == "response.cancel" for m in q.ws.sent)
        if delay:
            assert not q.pending[0].interrupted
    finally:
        await app.session.close()


def test_preview_preserves_a_quick_reply_for_a_longer_pause_unless_the_speaker_continues():
    from openskydive_bridge.live_openai import GPTLive
    from .test_gpt_live_preview import NEW

    gpt = GPTLive({})
    gpt.interrupt_playback()
    gpt.expect_continuation(True)
    for _ in range(36):
        assert gpt._playback.feed(NEW, None) == b""
    assert gpt.resume_playback() == NEW * 36
    gpt.interrupt_playback()
    for _ in range(6):
        gpt._playback.feed(bytes(960), None)
    assert gpt._playback.feed(OLD, None) == b""
    gpt.interrupt_playback()
    assert gpt.resume_playback() == b""


@pytest.mark.parametrize("final", ["嗯嗯", "停一下"])
async def test_preview_ducks_at_onset_without_queueing_a_second_copy(final):
    voice, peer, events, pauses = setup()
    voice._spotter = FakeSpotter(final, partial="")
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=OLD))
        for _ in range(3):
            voice.feed(LOUD)
        await until(lambda: len(peer.uplink) == 3)
        for _ in range(24):
            await peer.emit(LiveEvent("audio", data=OLD))
        assert len(played(events)) == 25 and pauses == [1]
        assert all(0 < int.from_bytes(b[:2], "little") <= 256 for b in played(events)[1:])
        for _ in range(15):
            voice.feed(QUIET)
        await until(lambda: len(peer.uplink) == 18)
        assert len(played(events)) == 25
        assert [e.type for e in events].count("voice_cut") == int(final == "停一下")
        if final == "嗯嗯":
            await peer.emit(LiveEvent("audio", data=OLD))
            assert played(events)[-1] == OLD
    finally:
        await voice.turn_off()


@pytest.mark.parametrize("stop", ["停一下", "stop"])
async def test_standalone_stop_keeps_late_audio_silent_until_a_new_request(stop):
    from openskydive_bridge.live_openai import ReplyAudio
    from .test_gpt_live_preview import NEW, SILENT

    voice, peer, events, pauses = setup()
    gate = ReplyAudio()
    peer.interrupt_playback = gate.cut
    peer.resume_playback = gate.resume

    async def speak(words):
        voice._spotter = FakeSpotter(words)
        total = len(peer.uplink) + 18
        for frame in [LOUD] * 3 + [QUIET] * 15:
            voice.feed(frame)
        await until(lambda: len(peer.uplink) == total)

    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        await peer.emit(LiveEvent("audio", data=gate.feed(OLD, None)))
        await speak(stop)
        for _ in range(6):
            gate.feed(SILENT, None)
        assert gate.feed(OLD, None) == b""
        await speak("")
        assert gate.feed(OLD, None) == b""
        for _ in range(6):
            gate.feed(SILENT, None)
        await speak("停一下，改说苹果")
        assert gate.feed(NEW, None) == NEW
        assert played(events) == [OLD] and pauses == [1, 1, 1]
    finally:
        await voice.turn_off()


@pytest.mark.parametrize("words,tail", [("只说城市名", 9), ("", 1), ("", 9), ("改成", 1)])
async def test_reply_arriving_before_local_vad_release_keeps_its_beginning_only_with_stable_words(words, tail):
    from openskydive_bridge.live_openai import GPTLive
    from .test_gpt_live_preview import NEW

    voice, peer, events, _ = setup()
    gpt = GPTLive({})
    peer.interrupt_playback = gpt.interrupt_playback
    peer.expect_continuation = gpt.expect_continuation
    peer.resume_playback = gpt.resume_playback
    voice._spotter = FakeSpotter(words)
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        for _ in range(5):
            voice.feed(LOUD)
        await until(lambda: len(peer.uplink) == 5)
        # A fresh answer overlaps 180 ms of a noisy VAD tail and the normal 300 ms release.
        if words == "改成":
            voice._spotter.partial = "改成上海市"
        for n, frame in enumerate([LOUD] * tail + [QUIET] * 15, 6):
            assert gpt._playback.feed(NEW, None) == b""
            voice.feed(frame)
            await until(lambda: len(peer.uplink) == n)
        assert b"".join(played(events)) == (NEW * 24 if words == "只说城市名" else b"")
        assert gpt.resume_playback() == b""
    finally:
        await voice.turn_off()


# RFC v2: over 0.6 s it cuts, whatever was heard (the ear decides what it was).
@pytest.mark.parametrize("level,final,keep", [(520, "", False), (520, "旁边的人在说话", False),
                                              (520, "停一下", False), (16384, "", False)])
async def test_faint_second_onset_while_waiting_for_a_reply(level, final, keep):
    from openskydive_bridge.live_openai import GPTLive
    from .test_gpt_live_preview import NEW

    voice, peer, events, _ = setup()
    gpt = GPTLive({})
    peer.interrupt_playback = gpt.interrupt_playback
    peer.resume_playback = gpt.resume_playback
    peer.expect_continuation = gpt.expect_continuation
    voice._spotter = FakeSpotter("法国的首都叫什么")
    try:
        voice.feed(QUIET)
        await until(lambda: voice._backend is not None)
        for frame in [LOUD] * 3 + [QUIET] * 45:
            voice.feed(frame)
        await until(lambda: len(peer.uplink) == 48)
        voice._spotter = FakeSpotter(final, partial="")
        noise = level.to_bytes(2, "little") * 320
        for _ in range(24):
            voice.feed(noise)
        await until(lambda: len(peer.uplink) == 72)
        for n, frame in enumerate([noise] * 34 + [QUIET] * 15, 73):
            if n == 80 or final == "停一下":
                voice._spotter.partial = final
            voice.feed(frame)
            await until(lambda: len(peer.uplink) == n)
            if n > 99:
                continue
            audio = gpt._playback.feed(NEW, None)
            if audio:
                await peer.emit(LiveEvent("audio", data=audio))
        assert b"".join(played(events)) == (NEW * 27 if keep else b"")
        if keep:
            assert [e.type for e in events].count("voice_cut") == 1
    finally:
        await voice.turn_off()


@pytest.mark.parametrize("reply,held", [("嗯嗯", False), ("好的", False), ("Mm-hmm.", False), ("我知道了", False),
                                        ("停", True)])  # by length: short is an ack, never a HOLD word (RFC v2)
async def test_a_backchannel_over_an_answer_leaves_a_running_task_running(reply, held):
    # GPU box, 2026-12-21: "嗯嗯" over an answer kept the answer playing but left the task paused.
    spotter = FakeSpotter("做到哪了")
    app = App(spotter=spotter, detector=SpeechDetector())
    try:
        await app.voice_on()
        await app.start()
        await app.speak()
        await app.backend.says(LiveEvent("audio", data=OLD))
        spotter.final, spotter.partial = reply, ""
        for block in [LOUD] * 4 + [QUIET] * 25:
            await app.live.listen(block)
        assert app.session._arbiter.paused is held  # "知" sounds like "止": it may be a misheard stop
    finally:
        await app.session.close()


@pytest.mark.parametrize("text, speech_s, final, ack", [
    ("嗯", 0.3, True, True), ("好的", 0.5, True, True), ("我知道了", 0.55, True, True),
    ("嗯嗯嗯嗯嗯嗯", 0.7, True, False),  # 0.6 s or more: the ear's
    ("停", 0.2, True, False), ("wait", 0.3, False, False),  # a HOLD word never
    ("", 0.3, False, True), ("", 0.3, True, False),  # no words yet: wait; none at the end: it may have been "停"
])
def test_an_ack_is_short_speech_that_is_no_hold(text, speech_s, final, ack):
    from openskydive_bridge.speech_detect import possible_ack
    assert possible_ack(text, speech_s, final=final) is ack
