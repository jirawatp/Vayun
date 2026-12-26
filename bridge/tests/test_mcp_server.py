import asyncio
import json
import os
import sys
from pathlib import Path

import pytest

pytest.importorskip("mcp")

from mcp import ClientSession, StdioServerParameters  # noqa: E402
from mcp.client.stdio import stdio_client  # noqa: E402
from mcp.server.fastmcp.exceptions import ToolError  # noqa: E402

from .fake_app import TOKEN, FakeApp, until  # noqa: E402
from .mcp_reference import mcp_server  # noqa: E402
from .mcp_reference.app_link import AppLink, AppUnavailable, Endpoint  # noqa: E402
from .mcp_reference.mcp_server import EVERY_TOOL_SET, build_server, tool_sets  # noqa: E402
from .mcp_reference.remote_control import RemoteControl  # noqa: E402


def serving(app, **options):
    remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, TOKEN)), **options)
    return build_server(remote, EVERY_TOOL_SET), remote


def returned(result):
    content = result[0] if isinstance(result, tuple) else result
    return json.loads(content[0].text)


async def absent():
    raise AppUnavailable()


DRIVE = ["act", "begin", "finish", "observe", "run_plan"]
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


async def test_drive_handoff_and_retry_status_reach_the_mcp_caller_on_the_same_task():
    """Wire the test socket to a real Session with a scripted desktop, forwarding the overlay's replies."""
    from .test_drive_safeguards import CHECK, CLICK, FULL, Page, TYPE
    from .test_driving import Driven

    async with FakeApp() as app:
        server, remote = await driving(app)
        drive = Driven(Page())
        await drive.begin()

        async def forward_events():
            for event in drive.events:
                await app.emit(event.type, **{k: v for k, v in event.fields.items() if k != "task"})
            drive.events.clear()

        async def through_app(action=None, label=None):
            index = len(app.steps())
            args = ({"title": action[0], "code": action[1], "request_id": label}
                    if action else {"app": "Notes"})
            call = asyncio.create_task(server.call_tool("act" if action else "observe", args))
            await until(lambda: len(app.steps()) > index)
            step_id, title, code = app.steps()[index]
            await drive.step((title, code), index + 1)
            answer = await drive.answered(index + 1)
            await forward_events()
            await app.answer_step(step_id, answer.outcome, answer.content, answer.is_error, answer.note)
            return returned(await call)

        try:
            first = await through_app(CLICK, "one")
            assert first["outcome"] == "ran"
            drive.desk.text = CHECK
            notice = await through_app()
            assert notice["phase"] == "paused" and "Resume" in notice["note"]
            assert (await through_app(TYPE, "two"))["outcome"] == "not_run"
            assert drive.desk.calls == [CLICK, ("Looking at Notes", "computer.app('Notes').read()")]
            await drive.send("resume", task="t1")
            await forward_events()
            drive.desk.text = "Ready"
            assert (await through_app())["phase"] == "working"
            assert drive.desk.calls[-1][1] == FULL[1]
            retry = returned(await server.call_tool("act", {"title": CLICK[0], "code": CLICK[1], "request_id": "one"}))
            assert retry["outcome"] == "not_run" and len(app.steps()) == 4
            last = await through_app(TYPE, "three")
            assert last["outcome"] == "ran" and first["task"] == notice["task"] == last["task"]
            assert drive.desk.calls.count(TYPE) == drive.desk.calls.count(CLICK) == drive.desk.turns == 1
        finally:
            await drive.session.close()
            await remote.close()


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


@pytest.mark.parametrize("code", ["mouse.move()", "note.click()", "note.type_text('draft')"])
async def test_act_retries_do_not_replay_input_or_disclose_the_original_reply(code):
    async with FakeApp() as app:
        server, remote = await driving(app)
        args = {"title": "Edit note", "code": code, "request_id": "edit-2.4_a"}
        first = asyncio.create_task(server.call_tool("act", args))
        try:
            await until(lambda: app.steps())
            assert args["request_id"] not in json.dumps(app.received)
            pending = returned(await asyncio.wait_for(server.call_tool("act", args), 1))
            assert pending["outcome"] == "not_run" and "observe" in pending["note"]
            assert pending["task"] == "app-1" and pending["phase"] == "working"
            await app.answer_step(app.steps()[0][0], content=[{"type": "text", "text": "Earlier result"}, PICTURE])
            assert returned(await first)["outcome"] == "ran"
            retry = await server.call_tool("act", {**args, "code": "another.click()"})
            assert returned(retry)["outcome"] == "not_run"
            assert "Earlier result" not in str(retry) and PICTURE["data"] not in str(retry)
            assert args["request_id"] not in str(retry) and len(app.steps()) == 1
        finally:
            await remote.close()
            await first


@pytest.mark.parametrize("cancel", [False, True])
async def test_act_retries_cannot_repeat_an_unanswered_or_cancelled_step(cancel):
    async with FakeApp() as app:
        server, remote = serving(app, wait_timeout=0.1 if not cancel else 2)
        await server.call_tool("begin", {"goal": "Draft a note"})
        # FastMCP must not turn the literal string "null" into an omitted identifier.
        args = {"title": "Write a note", "code": "note.type_text('draft')", "request_id": "null"}
        first = asyncio.create_task(server.call_tool("act", args))
        await until(lambda: app.steps())
        if cancel:
            first.cancel()
            with pytest.raises(asyncio.CancelledError):
                await first
        else:
            assert returned(await first)["outcome"] == "no_answer"
        try:
            assert returned(await asyncio.wait_for(server.call_tool("act", args), 1))["outcome"] == "not_run"
            assert len(app.steps()) == 1
        finally:
            await remote.close()


async def test_only_a_successful_begin_resets_request_ids_and_unlabelled_steps_are_unchanged():
    async with FakeApp() as app:
        server, remote = await driving(app)
        action = {"title": "Select note", "code": "note.click()"}
        labelled = {**action, "request_id": "1"}

        async def run(args):
            count = len(app.steps())
            sending = asyncio.create_task(server.call_tool("act", args))
            await until(lambda: len(app.steps()) > count)
            await app.answer_step(app.steps()[-1][0])
            assert returned(await sending)["outcome"] == "ran"

        try:
            await run(labelled)
            with pytest.raises(ToolError):
                await server.call_tool("begin", {"goal": "Busy"})
            assert returned(await asyncio.wait_for(server.call_tool("act", labelled), 1))["outcome"] == "not_run"
            await run({**labelled, "request_id": "2"})
            await run(action)
            await run(action)
            await server.call_tool("stop", {})
            await server.call_tool("begin", {"goal": "Select a new note"})
            await run(labelled)
            assert len(app.steps()) == 5
        finally:
            await remote.close()


@pytest.mark.parametrize("invalid", ["", "a" * 65, "a\n", "two words", "test/example", "ไทย"])
async def test_bad_request_ids_never_reach_the_app_or_appear_in_the_reply(invalid):
    async with FakeApp() as app:
        server, remote = serving(app, wait_timeout=0.1)
        await server.call_tool("begin", {"goal": "Choose a note"})
        try:
            args = {"title": "Choose", "code": "note.click()", "request_id": invalid}
            result = returned(await server.call_tool("act", args))
            assert result["outcome"] == "not_run" and "request_id" in result["note"]
            assert not invalid or invalid not in str(result)
            assert not app.steps()
        finally:
            await remote.close()


async def test_a_full_request_list_refuses_new_ids_and_never_forgets_an_earlier_one(monkeypatch):
    monkeypatch.setattr(mcp_server, "MAX_REQUEST_IDS", 1)
    async with FakeApp() as app:
        server, remote = await driving(app)
        action = {"title": "Move pointer", "code": "mouse.move()", "request_id": "a" * 64}
        try:
            moving = asyncio.create_task(server.call_tool("act", action))
            await until(lambda: app.steps())
            await app.answer_step(app.steps()[0][0])
            assert returned(await moving)["outcome"] == "ran"
            for label, reason in [("next", "limit"), (action["request_id"], "Duplicate")]:
                args = {**action, "request_id": label}
                reply = returned(await asyncio.wait_for(server.call_tool("act", args), 1))
                assert reply["outcome"] == "not_run" and reason in reply["note"]
            assert len(app.steps()) == 1
        finally:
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
    assert "request_id" in tools["act"].inputSchema["properties"]
    assert all(word in description for word in ("request_id", "observe", "CAPTCHA", "429", "official API"))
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
            args=["-m", "tests.mcp_reference.mcp_server"],
            cwd=Path(__file__).resolve().parents[1],
            env={"VAYUN_MCP_FILE": str(location), "PATH": os.environ.get("PATH", "")},
        )
        async with stdio_client(program) as (reading, writing), ClientSession(reading, writing) as session:
            await session.initialize()
            assert sorted(t.name for t in (await session.list_tools()).tools) == sorted(DRIVE + HANDOFF + SHARED)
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
