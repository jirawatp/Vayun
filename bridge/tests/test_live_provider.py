"""Provider selection from the overlay through the production factory, without audio, models or sockets."""
import json
from types import SimpleNamespace

import pytest

from openskydive_bridge import __main__ as bridge_main, live_openai, local_words, speech_detect
from openskydive_bridge.fake_agent import FakeAgent
from openskydive_bridge.live_voice import NO_VAD_MODEL
from openskydive_bridge.protocol import Command, parse_command
from openskydive_bridge.scope import EveryApp, OneApp
from openskydive_bridge.session import Session

from .test_live_voice import _silero_stand_in
from .test_local_words import FakeSpotter


@pytest.fixture
def configured(monkeypatch, tmp_path):
    env = {"OPENAI_API_KEY": "configured", "VAYUN_MCP_FILE": str(tmp_path / "mcp.json")}
    monkeypatch.setattr(bridge_main, "os", SimpleNamespace(environ=env))
    monkeypatch.setattr(live_openai, "installed", lambda: True)
    monkeypatch.setattr(speech_detect, "default_detector", _silero_stand_in)
    monkeypatch.setattr(local_words, "available", lambda: True)
    monkeypatch.setattr(local_words, "default_spotter", FakeSpotter)
    return env


def new_session(scope=EveryApp()):
    events = []
    build = bridge_main._live_voice(SimpleNamespace(fake=False), None)
    return Session(FakeAgent([]), events.append, scope=scope, live_voice=build), events


async def enable(session, **fields):
    line = dict(dir="command", type="set_live_voice", on=True, **fields)
    command = parse_command(json.dumps(line))
    assert command is not None
    await session.handle(command)


@pytest.mark.parametrize("switch", ["1", "0"])
async def test_cloud_voice_starts_tasks_early_only_with_the_switch_and_needs_the_local_words(configured, switch):
    configured.update(GEMINI_API_KEY="configured", VAYUN_EARLY_START=switch)
    session, _ = new_session()
    session.live._hands.hear = lambda words: None
    assert session.live._may_start_early() is (switch == "1") and session.live._require_local is True


@pytest.mark.parametrize("fields", [
    {"voice_provider": "gpt-live"}, {"voice_provider": "gpt-live", "voice_continuous": False},
    {"voice_provider": "gemini", "voice_continuous": True}, {"voice_provider": "qwen", "voice_continuous": True},
    {"voice_continuous": True},
])
async def test_continuous_audio_needs_both_explicit_choices(configured, fields):
    configured.update(GEMINI_API_KEY="configured", DASHSCOPE_API_KEY="configured",
                      DASHSCOPE_WORKSPACE_ID="ws-example", DASHSCOPE_REGION="cn-beijing")
    session, events = new_session()
    await enable(session, **fields)
    assert not session.live.on and events[-1].fields["reason"]


@pytest.mark.parametrize("task, idle", [(False, False), (True, False), (False, True), (True, True)])
async def test_preview_uses_its_own_backend_and_only_the_selected_pictures(configured, monkeypatch, task, idle):
    monkeypatch.setattr(local_words, "available", lambda: False)  # This path needs Silero only.
    session, events = new_session()
    await enable(session)  # Only OpenAI is configured. An implicit Gemini request cannot use it.
    assert not session.live.on
    preview = dict(voice_provider="gpt-live", voice_continuous=True)
    await enable(session, **preview, voice_screen=task, voice_screen_idle=idle)
    assert session.live.on and events[-1].type == "voice_ready"
    assert events[-2].fields["voice_provider"] == "gpt-live" and not events[-2].fields["connected"]
    count = len(events)
    await enable(session, **preview, voice_screen=not task, voice_screen_idle=not idle)
    await enable(session, voice_provider="gemini")
    assert len(events) == count and session.live.provider == "gpt-live"
    assert (session._voice_screen, session._voice_screen_idle) == (task, idle)
    assert session.live._hands.may_show_idle() is idle
    backend = session.live.providers[session.live.provider]()
    assert isinstance(backend, live_openai.GPTLive) and backend.video is (task or idle)
    await session.handle(Command("set_live_voice", {"on": False}))
    assert not session.live.on and not session.live._hands.screen_enabled()
    await enable(session, **preview)
    assert not session.live.providers["gpt-live"]().video
    await session.close()


async def test_preview_setup_errors_do_not_start_another_service(configured, monkeypatch):
    configured.update(GEMINI_API_KEY="configured", OPENAI_API_KEY=" ")
    preview = dict(voice_provider="gpt-live", voice_continuous=True)
    session, events = new_session()
    await enable(session, **preview)
    assert not session.live.on and "OPENAI_API_KEY" in events[-1].fields["reason"]
    configured["OPENAI_API_KEY"] = "configured"
    monkeypatch.setattr(live_openai, "installed", lambda: False)
    session, events = new_session()
    await enable(session, **preview)
    assert not session.live.on and "bridge[gpt-live]" in events[-1].fields["reason"]
    await enable(session, voice_provider="gemini")
    assert session.live.on and session.live.provider == "gemini"
    await session.close()


async def test_preview_still_requires_local_speech_detection(configured, monkeypatch):
    monkeypatch.setattr(speech_detect, "default_detector", speech_detect.FloorDetector)
    session, events = new_session()
    await enable(session, voice_provider="gpt-live", voice_continuous=True)
    assert not session.live.on and events[-1].fields["reason"] == NO_VAD_MODEL


async def test_preview_stays_off_in_demo_and_private_mode(configured):
    assert bridge_main._live_voice(SimpleNamespace(fake=True), None) is None
    session, events = new_session(OneApp("Mail"))
    await enable(session, voice_provider="gpt-live", voice_continuous=True)
    assert not session.live.on and "Private mode" in events[-1].fields["reason"]


async def test_preview_cannot_start_during_a_task_or_take_step_text(configured):
    preview = dict(voice_provider="gpt-live", voice_continuous=True, voice_screen=True)
    start = Command("start", {"task": "t1", "text": "Read the report", "mode": "act"})
    session, events = new_session()
    await session.handle(start)
    await enable(session, **preview)
    assert not session.live.on and "before a task" in events[-1].fields["reason"]
    await session.close()

    session, _ = new_session()
    await enable(session, **preview)
    await session.handle(start)
    hands = session.live._hands
    assert hands.may_show() and not hands.may_show_idle() and hands.progress() == ""
    await session.handle(Command("private_mode", {"on": True}))
    await session.handle(Command("private_mode", {"on": False}))
    assert not session.live.on and not hands.may_show() and not hands.screen_enabled()
    await session.close()


async def test_openrouter_is_a_full_voice_with_its_own_key(configured):
    configured["OPENROUTER_API_KEY"] = "configured"
    session, _ = new_session()
    await enable(session, voice_provider="openrouter", voice_screen=True, voice_answers=True)
    assert session.live.on and type(session.live.providers["openrouter"]()).__name__ == "OpenRouterRealtime"
    assert "openrouter" in session.live.keep_open and session._voice_screen and session._voice_answers


async def test_a_blank_openrouter_key_is_no_voice(configured):
    configured["OPENROUTER_API_KEY"] = " "
    session, events = new_session()
    await enable(session, voice_provider="openrouter")
    assert not session.live.on and "openrouter" in events[-1].fields["reason"]
