"""The bridge builds its agent as soon as it starts, so the first command does not wait for the whole build."""

import asyncio
import io
import json
import threading
from unittest.mock import Mock

import pytest

from openskydive_bridge import __main__ as bridge
from openskydive_bridge import real_desktop
from openskydive_bridge.fake_agent import DemoDesktop
from openskydive_bridge.redact import Redactor

from .test_build_off_loop import AGENTS, BUILD, TICK, _run
from .test_server import EOF_LINE, START, Pipe


class Bridge:
    """The real start-up (``__main__._run``) around ``agent``, with a pipe for the app's lines."""

    def __init__(self, agent, monkeypatch):
        self.agent = agent
        self.pipe = Pipe()
        self.out = io.StringIO()
        monkeypatch.setattr(bridge, "_agent", lambda args, session: agent)
        monkeypatch.setattr(bridge, "_desktop", lambda args: DemoDesktop(step_delay=0))
        monkeypatch.setattr(bridge, "stdin_reader", lambda: self.pipe.read_line)
        monkeypatch.setattr(bridge, "claim_stdout", lambda: self.out)
        monkeypatch.setattr(bridge, "end_within", lambda seconds: None)  # it ends the whole process, tests included
        self.running = asyncio.create_task(bridge._run(bridge._arguments(["--fake"]), Redactor.from_env({})))

    def events(self):
        return [json.loads(line) for line in self.out.getvalue().splitlines()]

    async def until(self, condition):
        async with asyncio.timeout(BUILD * 5):
            while not condition():
                await asyncio.sleep(TICK)

    async def close(self):
        self.pipe.write(EOF_LINE)
        await self.running


@pytest.mark.parametrize("cls", AGENTS)
async def test_the_agent_is_built_before_any_command_and_the_first_command_uses_it(cls, monkeypatch):
    app = Bridge(cls(), monkeypatch)
    await app.until(lambda: app.agent._agent is not None)
    built = app.agent._agent
    assert built.invoked == 0 and app.events() == []  # nothing was asked of the agent or told to the app
    app.pipe.write(START)
    await app.until(lambda: any(event["type"] == "done" for event in app.events()))
    assert app.agent.builds == 1 and built.invoked == 1
    await app.close()
    assert built.closed


@pytest.mark.parametrize("cls", AGENTS)
async def test_a_command_during_the_early_build_waits_for_that_build(cls, monkeypatch):
    app = Bridge(cls(), monkeypatch)
    app.pipe.write(START)
    await app.until(lambda: any(event["type"] == "done" for event in app.events()))
    assert app.agent.builds == 1
    await app.close()


@pytest.mark.parametrize("cls", AGENTS)
async def test_an_early_build_that_fails_is_not_shown_and_the_first_command_builds_again(cls, monkeypatch):
    agent = cls()
    agent.fail_next = True
    app = Bridge(agent, monkeypatch)
    await app.until(lambda: agent.builds == 1 and agent._building is None)
    assert app.events() == []
    app.pipe.write(START)
    await app.until(lambda: any(event["type"] == "done" for event in app.events()))
    assert agent.builds == 2
    await app.close()


@pytest.mark.parametrize("cls", AGENTS)
async def test_the_app_closing_during_the_early_build_closes_what_it_builds(cls, monkeypatch):
    app = Bridge(cls(), monkeypatch)
    await app.until(lambda: app.agent.builds == 1)
    building = app.agent._building
    await app.close()
    assert building.result().closed and app.agent._agent is None


@pytest.mark.parametrize("cls", AGENTS)
async def test_the_local_model_asked_to_load_with_the_agent_waits_for_the_first_command(cls, monkeypatch):
    monkeypatch.setenv("VAYUN_LOCATE_PRELOAD", "1")
    app = Bridge(cls(), monkeypatch)
    await asyncio.sleep(BUILD / 4)
    assert app.agent.builds == 0
    app.pipe.write(START)
    await app.until(lambda: any(event["type"] == "done" for event in app.events()))
    assert app.agent.builds == 1
    await app.close()


@pytest.mark.parametrize("cls", AGENTS)
async def test_mcp_start_leaves_the_builtin_model_for_the_first_local_request(cls, monkeypatch):
    monkeypatch.setenv("VAYUN_DEFER_AGENT", "1")
    app = Bridge(cls(), monkeypatch)
    try:
        await asyncio.sleep(BUILD / 4)
        assert app.agent.builds == 0
        app.pipe.write(START)
        await app.until(lambda: any(event["type"] == "done" for event in app.events()))
        assert app.agent.builds == 1 and app.agent._agent.invoked == 1
    finally:
        await app.close()


@pytest.mark.parametrize("cls", AGENTS)
async def test_warming_a_built_agent_builds_nothing(cls):
    agent = cls()
    await _run(agent)
    agent.warm()
    agent.warm()
    assert agent._building is None and agent.builds == 1


async def test_mcp_prepares_only_the_driver_imports_and_stop_cancels_the_wait(monkeypatch):
    desktop = real_desktop.ComputerUseDesktop()
    config, connection, check = Mock(), Mock(), Mock()
    loading, release = asyncio.Event(), threading.Event()
    loop = asyncio.get_running_loop()
    owner = threading.get_ident()

    def load():
        assert threading.get_ident() != owner
        loop.call_soon_threadsafe(loading.set)
        assert release.wait(5)
        return config, connection

    monkeypatch.setattr(real_desktop, "_driver_types", load)
    monkeypatch.setattr(real_desktop.driver_patches, "require", check)
    agent = Mock()
    bridge._warm(agent, {"VAYUN_DEFER_AGENT": "1"}, desktop)
    try:
        await asyncio.wait_for(loading.wait(), 2)
        first = asyncio.create_task(desktop._ready())
        await asyncio.sleep(0)
        first.cancel()
        with pytest.raises(asyncio.CancelledError):
            await first
        agent.warm.assert_not_called()
        connection.assert_not_called()
        check.assert_not_called()
    finally:
        release.set()
    assert await desktop._ready() is connection.return_value
    assert await desktop._ready() is connection.return_value
    check.assert_called_once_with()
    connection.assert_called_once_with(config.return_value.mcp_config.return_value)


async def test_failed_driver_import_does_not_skip_the_patch_check_on_retry(monkeypatch):
    desktop = real_desktop.ComputerUseDesktop()
    load = Mock(side_effect=[ImportError, (Mock(), Mock())])
    monkeypatch.setattr(real_desktop, "_driver_types", load)
    check = Mock(side_effect=RuntimeError("missing patch"))
    monkeypatch.setattr(real_desktop.driver_patches, "require", check)
    with pytest.raises(ImportError):
        await desktop._ready()
    with pytest.raises(RuntimeError, match="missing patch"):
        await desktop._ready()
    assert desktop._connection is None
    assert load.call_count == 2
    check.assert_called_once_with()
