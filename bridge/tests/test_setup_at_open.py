"""The bridge builds its agent as soon as it starts, so the first command does not wait for the whole build."""

import asyncio
import io
import json

import pytest

from openskydive_bridge import __main__ as bridge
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
async def test_warming_a_built_agent_builds_nothing(cls):
    agent = cls()
    await _run(agent)
    agent.warm()
    agent.warm()
    assert agent._building is None and agent.builds == 1
