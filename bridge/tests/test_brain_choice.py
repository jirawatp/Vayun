"""The Qwen brain as the person's choice: the app sets VAYUN_BRAIN from Settings, Private mode never runs it,
and each run tells the panel which model it asks."""

import asyncio

import pytest

from openskydive_bridge import __main__ as bridge_main
from openskydive_bridge import session as session_module
from openskydive_bridge import live_brain, live_gemini, live_qwen
from openskydive_bridge.chat_wire import ChatWire
from openskydive_bridge.fake_agent import DEMO_SCRIPT, FakeAgent
from openskydive_bridge.model_config import ConfigError
from openskydive_bridge.session import Session
from openskydive_bridge.scope import EveryApp

from .test_session import command

BRAIN = {"VAYUN_BRAIN": "qwen-omni"}


def _args(*argv):
    return bridge_main._arguments(list(argv))


def _clean(monkeypatch):
    for name in ("VAYUN_BRAIN", "VAYUN_AGENT", "VAYUN_PROVIDER", "VAYUN_MODEL"):
        monkeypatch.delenv(name, raising=False)


@pytest.mark.parametrize("brain", ["qwen-omni", "gemini-live"])
def test_private_mode_drops_the_brain_from_the_agents_environment(monkeypatch, brain):
    _clean(monkeypatch)
    monkeypatch.setenv("VAYUN_BRAIN", brain)
    assert bridge_main._agent_env(_args())["VAYUN_BRAIN"] == brain
    for private in (_args("--private-app", "Mail"), _args("--private-app", "")):
        env = bridge_main._agent_env(private)
        assert "VAYUN_BRAIN" not in env
        assert bridge_main._task_model(private, env) == ("openrouter/qwen/qwen4-35b-a3b", False)


def test_the_label_names_the_brain_only_when_the_jiuwen_agent_runs_it(monkeypatch):
    _clean(monkeypatch)
    args = _args()
    assert bridge_main._task_model(args, {}) == ("openrouter/qwen/qwen4-35b-a3b", False)
    assert bridge_main._task_model(args, {"VAYUN_PROVIDER": "ollama", "VAYUN_MODEL": "qwen3-vl"}) == (
        "ollama/qwen3-vl", False)
    assert bridge_main._task_model(args, BRAIN) == (live_qwen.MODEL, True)
    assert bridge_main._task_model(args, {"VAYUN_BRAIN": "gemini-live"}) == (live_gemini.DEFAULT_MODEL, True)
    # The classic agent has no brain seat: it runs the configured model, and the label says so.
    assert bridge_main._task_model(args, {**BRAIN, "VAYUN_AGENT": "classic"})[1] is False
    # A misspelt choice runs no model (each task fails with why): no label.
    assert bridge_main._task_model(args, {"VAYUN_BRAIN": "gemini"}) is None
    assert bridge_main._task_model(_args("--fake"), BRAIN) is None


async def test_each_run_says_its_model_right_after_thinking():
    events = []
    session = Session(FakeAgent(DEMO_SCRIPT, step_delay=0), events.append, scope=EveryApp(), confirm=False,
                      task_model=(live_qwen.MODEL, True))
    try:
        await session.handle(command("start", task="t1", text="Export this report", mode="dry"))
        kinds = [e.type for e in events]
        at = kinds.index("thinking")
        assert events[at + 1].type == "task_model"
        assert dict(events[at + 1].fields) == {"task": "t1", "model": live_qwen.MODEL, "brain": True}
    finally:
        await session.close()


async def test_no_label_without_a_model():
    events = []
    session = Session(FakeAgent(DEMO_SCRIPT, step_delay=0), events.append, scope=EveryApp(), confirm=False)
    try:
        await session.handle(command("start", task="t1", text="Export this report", mode="dry"))
        assert "task_model" not in [e.type for e in events]
    finally:
        await session.close()


class _Waits:
    """An agent whose run waits until it is cancelled, as a model call in flight does."""

    async def run(self, query, conversation_id, emit, authorize):
        await asyncio.Event().wait()

    async def close(self):
        return None


def _session(events, brain):
    return Session(_Waits(), events.append, scope=EveryApp(), confirm=False,
                   task_model=(live_qwen.MODEL, brain))


async def test_private_mode_during_a_brain_task_ends_it_at_once_and_no_later_run_asks_the_brain():
    events = []
    session = _session(events, brain=True)
    try:
        await session.handle(command("start", task="t1", text="Export this report", mode="act"))
        await session.handle(command("private_mode", on=True))
        failed = [e for e in events if e.type == "failed"]
        assert [dict(f.fields)["reason"] for f in failed] == [session_module.BRAIN_PRIVATE]
        assert not session._running()
        await session.handle(command("start", task="t2", text="Again", mode="act"))
        second = [e for e in events if e.type == "failed" and e.fields["task"] == "t2"]
        assert second and second[0].fields["reason"] == session_module.BRAIN_PRIVATE
        assert [e.type for e in events if e.fields.get("task") == "t2"] == ["failed"]
    finally:
        await session.close()


async def test_private_mode_leaves_a_task_of_the_configured_model_running():
    events = []
    session = _session(events, brain=False)
    try:
        await session.handle(command("start", task="t1", text="Export this report", mode="act"))
        await session.handle(command("private_mode", on=True))
        assert session._running()
        assert "failed" not in [e.type for e in events]
    finally:
        await session.close()


def test_the_brain_ignores_a_cap_that_is_not_a_finite_amount_zero_or_more():
    from openskydive_bridge import live_brain

    def cap(value):
        return live_brain.spend_cap({live_brain.CAP_VARIABLE: value})

    assert cap("2") == 2.0
    assert cap(" 0.25 ") == 0.25
    assert cap("0") == 0.0
    for bad in ["-1", "nan", "NaN", "inf", "-inf", "lots", ""]:
        assert cap(bad) == live_brain.DEFAULT_CAP_USD, bad
    assert live_brain.spend_cap({}) == live_brain.DEFAULT_CAP_USD


# ---- qwen4-local: a model server on this computer ----
LOCAL = {"VAYUN_BRAIN": "qwen4-local", "VAYUN_API_BASE": "http://127.0.0.1:18094/v1",
         "VAYUN_MODEL": "/models/qwen4"}


def test_local_qwen4_needs_no_cloud_settings_and_is_named_by_its_folder(monkeypatch):
    _clean(monkeypatch)
    assert bridge_main._task_model(_args(), LOCAL) == ("qwen4", True)
    wire = live_brain.wires(LOCAL, None)()
    assert isinstance(wire, ChatWire) and wire.model == "/models/qwen4"
    assert live_brain.LiveBrain(LOCAL, live_brain.wires(LOCAL, None)).model == "qwen4"  # what the panel shows


def test_local_qwen4_refuses_a_server_elsewhere_and_a_missing_model():
    for env in ({**LOCAL, "VAYUN_API_BASE": "https://openrouter.ai/api/v1"}, {**LOCAL, "VAYUN_MODEL": ""}):
        with pytest.raises(ConfigError):
            live_brain.wires(env, None)
