import asyncio
import json
import os
import sys

import pytest

pytest.importorskip("mcp")

from mcp import ClientSession, StdioServerParameters  # noqa: E402
from mcp.client.stdio import stdio_client  # noqa: E402
from mcp.server.fastmcp.exceptions import ToolError  # noqa: E402

from openskydive_bridge.app_link import AppLink, AppUnavailable, Endpoint  # noqa: E402
from openskydive_bridge.mcp_server import EVERY_TOOL_SET, build_server, tool_sets  # noqa: E402
from openskydive_bridge.remote_control import RemoteControl  # noqa: E402

from .fake_app import TOKEN, FakeApp, until  # noqa: E402


def serving(app, **options):
    remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, TOKEN)), **options)
    return build_server(remote, EVERY_TOOL_SET), remote


def returned(result):
    content = result[0] if isinstance(result, tuple) else result
    return json.loads(content[0].text)


async def absent():
    raise AppUnavailable()


DRIVE = ["act", "begin", "finish", "observe"]
HANDOFF = ["run_task", "set_mode"]
SHARED = ["stop", "task_status"]
PICTURE = {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}


async def names(tool_set):
    return sorted(tool.name for tool in await build_server(RemoteControl(absent), tool_set).list_tools())


async def test_both_ways_are_offered_unless_told_otherwise():
    assert await names(EVERY_TOOL_SET) == sorted(DRIVE + HANDOFF + SHARED)


async def test_either_way_can_be_turned_off():
    assert await names(tool_sets("drive")) == sorted(DRIVE + SHARED)
    assert await names(tool_sets("handoff")) == sorted(HANDOFF + SHARED)
    assert tool_sets("drive,handoff") == EVERY_TOOL_SET


def test_an_unknown_tool_set_is_refused():
    with pytest.raises(ValueError):
        tool_sets("drive,teleport")


async def driving(app):
    server, remote = serving(app)
    returned(await server.call_tool("begin", {"goal": "Mail the report to Dana"}))
    return server, remote


async def test_act_returns_the_outcome_then_what_the_desktop_showed():
    async with FakeApp() as app:
        server, remote = await driving(app)
        acting = asyncio.create_task(server.call_tool("act", {"title": "Click Send", "code": "mail.click()"}))
        await until(lambda: app.steps())
        await app.answer_step(app.steps()[0][0], content=[{"type": "text", "text": "Clicked"}, PICTURE])
        result = await asyncio.wait_for(acting, 2)
        content = result[0] if isinstance(result, tuple) else result
        assert json.loads(content[0].text) == {"task": "app-1", "outcome": "ran", "phase": "working"}
        assert content[1].text == "Clicked"
        assert (content[2].type, content[2].data, content[2].mimeType) == ("image", "iVBORw0KGgo=", "image/png")
        await remote.close()


async def test_observe_reads_the_screen_or_one_app():
    async with FakeApp() as app:
        server, remote = await driving(app)
        for sent, arguments in enumerate(({}, {"app": "Mail"}), start=1):
            looking = asyncio.create_task(server.call_tool("observe", arguments))
            await until(lambda: len(app.steps()) == sent)
            await app.answer_step(app.steps()[-1][0])
            await asyncio.wait_for(looking, 2)
        assert [code for _, _, code in app.steps()] == ["computer.read()", "computer.app('Mail').read()"]
        await remote.close()


async def test_finish_ends_the_driven_task():
    async with FakeApp() as app:
        server, remote = await driving(app)
        finishing = asyncio.create_task(server.call_tool("finish", {"summary": "Mailed it"}))
        await until(lambda: app.received[-1].get("type") == "finish")
        await app.done("Mailed it", steps=0)
        assert returned(await asyncio.wait_for(finishing, 2))["outcome"] == "done"
        await remote.close()


async def test_act_tells_the_calling_agent_how_it_is_checked_and_shown():
    tools = {tool.name: tool for tool in await build_server(RemoteControl(absent), EVERY_TOOL_SET).list_tools()}
    description = " ".join(tools["act"].description.split())
    assert "computer" in description and "title" in description
    assert "asks the user" in description and "stopped_by_user" in description
    assert sorted(tools["act"].inputSchema["required"]) == ["code", "title"]


async def test_every_tool_says_what_it_does_to_vayun():
    tools = await build_server(RemoteControl(absent), EVERY_TOOL_SET).list_tools()
    assert all("Vayun" in tool.description for tool in tools)


async def test_run_task_tells_the_calling_agent_what_to_expect():
    tools = {tool.name: tool for tool in await build_server(RemoteControl(absent), EVERY_TOOL_SET).list_tools()}
    description = " ".join(tools["run_task"].description.split())
    assert "operates the user's desktop apps" in description
    assert "overlay" in description
    assert "answered by the user" in description and "may wait" in description
    assert all(mode in description for mode in ("act", "dry", "guide"))
    assert tools["run_task"].inputSchema["required"] == ["text"]


async def test_run_task_waits_and_acts_unless_told_otherwise():
    async with FakeApp() as app:
        server, remote = serving(app)
        calling = asyncio.create_task(server.call_tool("run_task", {"text": "Export this report"}))
        await until(lambda: app.busy)
        await app.step(1, "Clicking Export")
        await app.done("Saved Q3-revenue.pdf to Desktop", steps=1)
        assert returned(await asyncio.wait_for(calling, 2)) == {
            "task": "app-1", "outcome": "done", "steps": ["Clicking Export"],
            "summary": "Saved Q3-revenue.pdf to Desktop",
        }
        assert app.received == [{"type": "run_task", "text": "Export this report", "mode": "act"}]
        await remote.close()


async def test_run_task_without_waiting_returns_the_task_id():
    async with FakeApp() as app:
        server, remote = serving(app)
        result = returned(await server.call_tool("run_task", {"text": "Export", "mode": "guide", "wait": False}))
        assert result["task"] == "app-1" and app.received[0]["mode"] == "guide"
        await remote.close()


async def test_status_stop_and_mode_reach_the_app():
    async with FakeApp() as app:
        server, remote = serving(app)
        await server.call_tool("run_task", {"text": "Export", "wait": False})
        assert returned(await server.call_tool("task_status", {}))["phase"] == "working"
        assert returned(await server.call_tool("stop", {}))["phase"] == "stopped"
        assert returned(await server.call_tool("set_mode", {"mode": "dry"})) == {"mode": "dry"}
        await until(lambda: len(app.received) == 3)
        assert app.received[1:] == [{"type": "stop"}, {"type": "set_mode", "mode": "dry"}]
        await remote.close()


async def test_without_the_app_the_tool_fails_with_what_to_do():
    with pytest.raises(ToolError) as error:
        await build_server(RemoteControl(absent), EVERY_TOOL_SET).call_tool("run_task", {"text": "Export this report"})
    assert "Vayun is not running, or MCP is off in Settings → Privacy and safety" in str(error.value)


async def test_a_busy_app_fails_the_tool_with_a_plain_sentence():
    async with FakeApp() as app:
        app.busy = True
        server, remote = serving(app)
        with pytest.raises(ToolError) as error:
            await server.call_tool("run_task", {"text": "Export this report"})
        assert "Vayun is busy with another task" in str(error.value)
        await remote.close()


async def test_the_program_finds_the_app_through_its_file_and_serves_the_tools(tmp_path):
    async with FakeApp() as app:
        location = tmp_path / "mcp.json"
        location.write_text(json.dumps({"port": app.port, "token": TOKEN}))
        program = StdioServerParameters(
            command=sys.executable,
            args=["-m", "openskydive_bridge.mcp_server"],
            env={"VAYUN_MCP_FILE": str(location), "PATH": os.environ.get("PATH", "")},
        )
        async with stdio_client(program) as (reading, writing), ClientSession(reading, writing) as session:
            await session.initialize()
            assert len((await session.list_tools()).tools) == 8
            result = await session.call_tool("set_mode", {"mode": "guide"})
            assert not result.isError and json.loads(result.content[0].text) == {"mode": "guide"}
            await until(lambda: app.received)
            assert app.received == [{"type": "set_mode", "mode": "guide"}]
            missing = await session.call_tool("set_mode", {"mode": "fly"})
            assert missing.isError and "Unknown mode 'fly'" in missing.content[0].text


async def test_act_passes_on_only_text_and_images_it_can_show_and_keeps_other_scripts():
    async with FakeApp() as app:
        server, remote = await driving(app)
        acting = asyncio.create_task(server.call_tool("act", {"title": "Écrire à Dana", "code": "x()"}))
        await until(lambda: app.steps())
        odd = [{"type": "text"}, {"type": "image", "data": "x"}, {"type": "image", "mimeType": "image/png"},
               {"type": "resource", "text": "r"}, {"type": "text", "text": "Prêt"}]
        await app.answer_step(app.steps()[0][0], content=odd, note="Déjà fait")
        result = await asyncio.wait_for(acting, 2)
        content = result[0] if isinstance(result, tuple) else result
        assert [block.text for block in content[1:]] == ["Prêt"]
        assert "Déjà fait" in content[0].text
        await remote.close()


def test_an_empty_tool_set_is_refused_by_name():
    with pytest.raises(ValueError, match="Unknown tool set ' , '"):
        tool_sets(" , ")
