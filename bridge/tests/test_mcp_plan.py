"""Plans run over the real MCP dispatcher with an app socket and synthetic observations."""

import asyncio
from contextlib import asynccontextmanager
import json

import pytest

pytest.importorskip("mcp")

from openskydive_bridge.app_link import AppLink, Endpoint
from openskydive_bridge.mcp_server import EVERY_TOOL_SET, build_server, local_checks_enabled, _settings_file
from openskydive_bridge.remote_control import RemoteControl
from openskydive_bridge.authorizer import NOT_RUN
from openskydive_bridge import plan_runner

from .fake_app import FakeApp, TOKEN, until
from .test_mcp_server import returned


READ = 'computer.app("Notes").read(view="tree", full=True)'
LIST = 'print(computer.list_windows(app_name="Notes"))'
CLICK = 'computer.app("Notes").element(1).click()'
NEXT = 'computer.app("Notes").element(2).click()'
FIRST = {"kind": "click", "element": 1, "label": "One", "title": "Choose one",
         "expect": {"kind": "screen_change"}}
SECOND = {**FIRST, "element": 2, "label": "Two", "title": "Choose two",
          "expect": {"kind": "tree_text", "text": "text Two chosen"}}


def tree(status="0", second="Two", window=0):
    return f'Window {window}, App: "Notes"\nTree: full\n1 button One\n2 button {second}\n3 {status}'


def args(*steps, label="p1"):
    return {"app": "Notes", "steps": list(steps), "request_id": label}


@asynccontextmanager
async def running(*steps, checks=lambda: False, timeout=3, provider=None, mode="act"):
    async with FakeApp() as app:
        remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, TOKEN)), wait_timeout=timeout)
        server = build_server(remote, EVERY_TOOL_SET, local_checks=checks, decision_provider=provider)
        await server.call_tool("begin", {"goal": "Use the display", "mode": mode})
        plan = asyncio.create_task(server.call_tool("run_plan", args(*steps)))
        try:
            yield app, server, plan
        finally:
            plan.cancel()
            await asyncio.gather(plan, return_exceptions=True)
            await remote.close()


async def answer(app, code, text="", **kwargs):
    await until(lambda: app._step_senders)
    request = app.received[-1]
    assert request["type"] == "plan_step" and request["code"] == code
    await app.answer_step(request["id"], content=[{"type": "text", "text": text}], **kwargs)


async def initial(app):
    await answer(app, READ, tree())
    await answer(app, LIST, "app=0 window=0 'Notes'")


async def test_a_similar_but_different_initial_label_must_not_be_clicked():
    async with running(FIRST, SECOND) as (app, _, plan):
        await answer(app, READ, tree(second="Two more"))
        await answer(app, LIST, "app=0 window=0 'Notes'")
        await until(lambda: plan.done() or len(app.steps()) > 2)
        assert len(app.steps()) == 2
        assert not returned(await plan)["complete"]


@pytest.mark.parametrize("steps", [
    [], [FIRST] * 13,
    [FIRST, {**SECOND, "label": " "}],
    [FIRST, {**SECOND, "kind": "type", "text": "two\nlines"}],
    [FIRST, {**SECOND, "expect": {"kind": "tree_text"}}],
    [FIRST, {**SECOND, "kind": "scroll"}],
    [FIRST, {**SECOND, "text": "unexpected"}],
])
async def test_malformed_suffix_cannot_run_a_valid_prefix(steps):
    async with running(*steps) as (app, _, plan):
        assert returned(await plan)["outcome"] == "not_run"
        assert not app.steps()


@pytest.mark.parametrize("after", [
    tree("text One chosen", "Two expired"),
    tree("text One chosen", window=1),
    "Tree: diff\n3 text changed", "Tree: unchanged", "Tree: unavailable", "",
])
async def test_changed_target_window_or_missing_tree_ends_sequence(after):
    async with running(FIRST, SECOND) as (app, _, plan):
        await initial(app)
        await answer(app, CLICK)
        await answer(app, READ, after)
        result = returned(await plan)
        assert not result["complete"]
        assert result["verified"] <= 1
        assert [s[2] for s in app.steps()] == [READ, LIST, CLICK, READ]


async def test_no_unchecked_transition_or_caller_override_is_in_the_schema():
    async with running(FIRST) as (_, server, plan):
        tool = next(t for t in await server.list_tools() if t.name == "run_plan")
        assert set(tool.inputSchema["required"]) == {"app", "steps", "request_id"}
        schema = json.dumps(tool.inputSchema)
        for name in ("code", "allow", "decision", "localDecisionModel", "at", "none", "region_change"):
            assert f'"{name}"' not in schema
        plan.cancel()


async def test_pending_cancelled_and_duplicate_plans_cannot_interleave_or_replay_input():
    async with running(FIRST, SECOND) as (app, server, plan):
        await initial(app)
        await until(lambda: len(app.steps()) == 3)
        assert returned(await server.call_tool("run_plan", args(FIRST, label="another")))["outcome"] == "not_run"
        action = {"title": "Other", "code": NEXT, "request_id": "p1"}
        assert returned(await server.call_tool("act", action))["outcome"] == "not_run"
        assert returned(await server.call_tool("task_status", {}))["phase"] == "working"
        plan.cancel()
        await asyncio.gather(plan, return_exceptions=True)
        await answer(app, CLICK)
        for name, arguments in (("run_plan", args(FIRST)), ("act", action)):
            assert "Duplicate" in returned(await server.call_tool(name, arguments))["note"]
        assert len(app.steps()) == 3


async def test_next_observe_refreshes_the_callers_hidden_diff_base_once():
    async with running(FIRST) as (app, server, plan):
        await initial(app)
        await answer(app, CLICK)
        await answer(app, READ, tree("text One chosen"))
        assert returned(await plan)["complete"]
        for code in ("computer.app('Notes').read(full=True)", "computer.app('Notes').read()"):
            start = len(app.steps())
            call = asyncio.create_task(server.call_tool("observe", {"app": "Notes"}))
            await until(lambda: len(app.steps()) > start)
            step_id, _, sent = app.steps()[-1]
            assert sent == code
            await app.answer_step(step_id, content=[{"type": "text", "text": tree()}])
            assert returned(await call)["outcome"] == "ran"


@pytest.mark.parametrize("event", ["pause_resume", "disconnect", "stop", "handoff", "failure"])
async def test_interruptions_end_the_plan_even_during_the_check(event):
    async with running(FIRST, SECOND) as (app, server, plan):
        await initial(app)
        await answer(app, CLICK)
        await until(lambda: len(app.steps()) == 4)
        if event == "disconnect":
            await app.drop_clients()
        elif event == "stop":
            await server.call_tool("stop", {})
        else:
            if event == "pause_resume":
                await app.emit("paused", reason="mouse")
                await app.emit("resumed")
            await answer(app, READ, tree("text One chosen"),
                         note="Review this" if event == "handoff" else "", is_error=event == "failure")
        assert not returned(await asyncio.wait_for(plan, 1))["complete"]
        assert len(app.steps()) == 4


async def test_no_retry_on_timeout():
    async with running(FIRST, SECOND, timeout=0.1) as (app, server, plan):
        await initial(app)
        assert returned(await asyncio.wait_for(plan, 1))["reason"] == "no_answer"
        assert "Duplicate" in returned(await server.call_tool("run_plan", args(FIRST)))["note"]
        assert len(app.steps()) == 3


@pytest.mark.parametrize("mode", ["guide", "dry"])
async def test_a_preview_never_reports_a_verified_input(mode):
    async with running(FIRST, SECOND) as (app, _, plan):
        await initial(app)
        for code in (CLICK, NEXT):
            await answer(app, code, outcome="not_run", note=NOT_RUN[mode])
        result = returned(await plan)
        assert result["outcome"] == "shown" and result["verified"] == 0 and not result["complete"]


async def test_type_targets_an_element_and_the_result_contains_no_entered_value():
    value = 'Thai draft "สวัสดี"'
    step = {**FIRST, "kind": "type", "text": value, "title": "Fill in value"}
    async with running(step) as (app, _, plan):
        await initial(app)
        await answer(app, f'computer.app("Notes").element(1).type_text({json.dumps(value, ensure_ascii=False)})')
        await answer(app, READ, tree(f"text {value}"))
        result = returned(await plan)
        assert result["complete"] and "draft" not in str(result) and "Tree:" not in str(result)


async def test_loading_delays_a_screen_change_until_the_status_settles():
    async with running(FIRST, SECOND, checks=lambda: True) as (app, _, plan):
        await initial(app)
        await answer(app, CLICK)
        await answer(app, READ, tree("status กำลังโหลด"))
        await answer(app, READ, tree("status พร้อม"))
        await answer(app, NEXT)
        await answer(app, READ, tree("text Two chosen"))
        result = returned(await plan)
        assert result["complete"] and result["verified"] == 2
        assert result["steps"][0]["local_status"] == "ready"


@pytest.mark.parametrize("status", ["status Loading", "alert Access denied", "status Saved"])
async def test_no_hint_can_satisfy_a_missing_exact_check(monkeypatch, status):
    monkeypatch.setitem(plan_runner.TIMEOUTS, "tree_text", 0)
    async with running(SECOND, FIRST, checks=lambda: True) as (app, _, plan):
        await initial(app)
        await answer(app, NEXT)
        await answer(app, READ, tree(status))
        result = returned(await plan)
        assert not result["complete"] and not result["verified"]
        assert result["steps"][0]["local_status"] in ("blocked", "loading", "ready")
        assert len(app.steps()) == 4


async def test_live_setting_enables_block_detection_without_granting_control(tmp_path):
    path = tmp_path / "settings.json"
    settings = {"mcpEnabled": True, "privateMode": False, "localDecisionModel": True}
    async with running(FIRST, SECOND, checks=lambda: local_checks_enabled(path)) as (app, _, plan):
        await initial(app)
        await answer(app, CLICK)
        path.write_text(json.dumps(settings))
        await answer(app, READ, tree("alert Access denied"))
        result = returned(await plan)
        assert not result["complete"] and result["steps"][0]["local_status"] == "blocked"
        assert len(app.steps()) == 4


def test_only_an_explicit_saved_opt_in_allows_the_local_check(tmp_path):
    location = tmp_path / "mcp.json"
    path = _settings_file(location, {}, "win32", tmp_path)
    assert path == tmp_path / "settings.json" and not local_checks_enabled(path)
    assert _settings_file(location, {}, "linux", tmp_path) == tmp_path / ".config/com.jirawatp.vayun/settings.json"
    path.write_text("broken")
    assert not local_checks_enabled(path)
    settings = {"mcpEnabled": True, "privateMode": False, "localDecisionModel": True}
    for change in ({"mcpEnabled": False}, {"privateMode": True}, {"localDecisionModel": "true"},
                   {"localDecisionModel": 1}, {"localDecisionModel": False}):
        path.write_text(json.dumps({**settings, **change}))
        assert not local_checks_enabled(path)
