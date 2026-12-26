"""Provider selection and model traffic use synthetic settings and the fake app's own socket."""

import asyncio
import json
from pathlib import Path
from uuid import UUID

import pytest

pytest.importorskip("mcp")

from openskydive_bridge import plan_runner
from openskydive_bridge.decision_model import BUILTIN, DecisionChoice, external_labels

from .fake_app import until
from .mcp_reference import remote_control
from .mcp_reference.mcp_server import decision_provider
from .test_mcp_plan import CLICK, FIRST, NEXT, READ, SECOND, answer, initial, running, tree
from .test_mcp_server import returned


FIXTURE = Path(__file__).parents[2] / "protocol/mcp-decision.jsonl"
REQUEST, RESPONSE = map(json.loads, FIXTURE.read_text(encoding="utf-8").splitlines())
OPT_IN = {"mcpEnabled": True, "privateMode": False, "localDecisionModel": True}
EXTERNAL = {**OPT_IN, "decisionProvider": "ollama", "decisionModel": "test-helper"}
DECISIONS = {**OPT_IN, "decisionProvider": "openai-decisions", "decisionModel": "gpt-6-luna"}


def chosen():
    return DecisionChoice("ollama", "test-helper")


def requests(app):
    return [r for r in app.received if r["type"] == "decision_check"]


async def prompted(app, text="status Export in progress"):
    await initial(app)
    await answer(app, CLICK)
    await answer(app, READ, tree(text))
    await until(lambda: requests(app))
    request, = requests(app)
    return {**RESPONSE, "task": app.task, "id": request["id"]}


def test_selection_needs_an_enabled_and_valid_saved_choice(tmp_path):
    path = tmp_path / "settings.json"
    for data in ([], None, {}, EXTERNAL | {"decisionProvider": []}, EXTERNAL | {"decisionProvider": "other"},
                 EXTERNAL | {"decisionProvider": "custom"}, EXTERNAL | {"decisionModel": "  "},
                 EXTERNAL | {"privateMode": 0}, EXTERNAL | {"mcpEnabled": 1}, EXTERNAL | {"decisionAddress": []}):
        path.write_text(json.dumps(data))
        assert decision_provider(path) is None
    path.write_text(json.dumps(OPT_IN))
    assert decision_provider(path) == BUILTIN
    for name in ("ollama", "lmstudio", "openai", "google", "deepseek", "openrouter", "custom"):
        address = "http://localhost:8900/v1" if name == "custom" else ""
        path.write_text(json.dumps(EXTERNAL | {"decisionProvider": name, "decisionAddress": address}))
        assert decision_provider(path) == DecisionChoice(name, "test-helper", address)


def test_openai_decisions_preserves_the_selected_model_and_stays_distinct_from_chat(tmp_path):
    path = tmp_path / "settings.json"
    for change in ({"decisionAddress": "https://example.invalid/v1"}, {"privateMode": True}):
        path.write_text(json.dumps(DECISIONS | change))
        assert decision_provider(path) is None
    for provider in ("openai-decisions", "openai"):
        for model in ("gpt-6-luna", "gpt-5.4-mini", "org/model_v2:fast+3@dev.1", "x" * 128):
            path.write_text(json.dumps(OPT_IN | {"decisionProvider": provider, "decisionModel": model}))
            assert decision_provider(path) == DecisionChoice(provider, model)


def test_openai_decisions_rejects_invalid_model_ids_without_a_fallback(tmp_path):
    path = tmp_path / "settings.json"
    for model in (None, [], 123, "", "gpt-6-luna ", "two words", "_model", "módel", "x" * 129,
                  "https://example.invalid", "model?", "model\n"):
        path.write_text(json.dumps(DECISIONS | {"decisionModel": model}))
        assert decision_provider(path) is None


@pytest.mark.parametrize("field", [
    "text Done", "label Saved", "static text Failed", "input Loading", "button Ready",
    "text field Draft\n  4 status Ready", "log Changes\n  5 alert Done",
    "group Previous history\n  5 status Done", "editabletext box\n  5 alert Done",
    "document History\n  4 status Saved", "alert User label", "status Password label",
    "notification อีเมล", "status payment", "status Transaction 42", "status Done 101%",
    "status IdentifyingStringWithLettersOnly", "notification user@example.invalid",
    "alert C:/example.txt", "status Saved | 5 edit New", "status Loading" + " " * 200 + "more",
    "status Echoed Draft", "status Current", "status Current  ", "status A", "status Saved ๖๗%",
    "status First\n4 status Second\n5 alert Third\n6 status Fourth\n7 alert Fifth",
])
def test_excludes_non_status_rows_identifiers_typed_content_and_old_labels(field):
    assert not external_labels(tree("text Current"), tree(field), ["echoed draft"])


def test_only_bounded_exact_new_labels_can_leave_the_proxy():
    after = tree("Alert Ready\n[4] progress indicator Uploading 25%\n5 notification กำลังบันทึก\n"
                 "6 StatusBar Saved\n7 status Ready\n8 text Other")
    assert set(external_labels(tree(), after, [])) == {"Ready", "Uploading 25%", "กำลังบันทึก", "Saved"}
    for bad in ("", "Tree: diff", tree() + "\nTree: full", tree() + " " * 131_072):
        assert not external_labels(bad, after, [])
        assert not external_labels(tree(), bad, [])


@pytest.mark.parametrize("settings", [EXTERNAL, DECISIONS], ids=["ollama", "openai-decisions"])
async def test_private_wire_is_bound_to_task_observation_and_request_and_loading_does_not_rebill(tmp_path, settings):
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(settings))
    async with running(FIRST, SECOND, provider=lambda: decision_provider(path)) as (app, _, plan):
        reply = await prompted(app, "status Export in progress\n4 text Other text")
        request, = requests(app)
        assert UUID(request["id"]).hex == request["id"]
        assert request == REQUEST | {"id": request["id"], "task": app.task, "step": app.steps()[-1][0]}
        for patch in ({"task": "another"}, {"id": REQUEST["id"]}, {"dir": "reply"}):
            await app.raw(json.dumps(reply | {"state": "blocked"} | patch))
        await app.raw(json.dumps(reply))
        await answer(app, READ, tree("status Export in progress"))
        await answer(app, READ, tree("status Saved"))
        await answer(app, NEXT)
        await answer(app, READ, tree("text Two chosen\n4 alert Finished"))
        await until(lambda: len(requests(app)) == 2)
        second = requests(app)[1]
        assert second["step"] == app.steps()[-1][0] and second["labels"] == ["Finished"]
        await app.raw(json.dumps(reply | {"state": "blocked"}))  # late duplicate
        await app.raw(json.dumps(reply | {"id": second["id"], "state": "ready"}))
        await answer(app, READ, tree("text Two chosen\n4 alert Finished"))
        result = returned(await plan)
        assert result["complete"] and result["verified"] == 2 and len(requests(app)) == 2
        assert result["steps"][0]["decision_status"] == "loading"
        assert result["steps"][1]["decision_status"] == "ready"
        assert "Finished" not in str(result) and "Export" not in str(result)


@pytest.mark.parametrize("hint", ["ready", "unknown"])
async def test_positive_model_reply_still_requires_a_fresh_tree_and_the_expected_text(hint):
    async with running(SECOND, FIRST, provider=chosen) as (app, _, plan):
        await initial(app)
        await answer(app, NEXT)
        await answer(app, READ, tree("status Done\n4 text Two chosen"))
        await until(lambda: requests(app))
        await app.raw(json.dumps(RESPONSE | {"id": requests(app)[0]["id"], "task": app.task, "state": hint}))
        await answer(app, READ, tree("status Done", window=1))
        result = returned(await plan)
        assert not result["verified"] and not result["complete"] and len(app.steps()) == 5


async def test_loading_percentage_changes_do_not_authorize_a_second_step_or_trigger_another_request():
    async with running(FIRST, SECOND, provider=chosen) as (app, _, plan):
        reply = await prompted(app, "progressbar Sorting 5%")
        await app.raw(json.dumps(reply))
        await answer(app, READ, tree("progressbar Sorting 51%"))
        await answer(app, READ, tree("alert Save failed"))
        result = returned(await plan)
        assert not result["complete"] and result["steps"][0]["local_status"] == "blocked"
        assert len(requests(app)) == 1 and len(app.steps()) == 6


async def test_no_external_request_after_the_deadline(monkeypatch):
    monkeypatch.setitem(plan_runner.TIMEOUTS, "screen_change", 0)
    async with running(FIRST, provider=chosen) as (app, _, plan):
        await initial(app)
        await answer(app, CLICK)
        await answer(app, READ, tree("alert Done"))
        assert not returned(await plan)["complete"] and not requests(app)


async def test_a_status_that_repeats_typed_text_does_not_leave_the_proxy():
    step = {**FIRST, "kind": "type", "text": "Test draft"}
    async with running(step, provider=chosen) as (app, _, plan):
        await initial(app)
        await answer(app, 'computer.app("Notes").element(1).type_text("Test draft")')
        await answer(app, READ, tree("status Saved test draft"))
        assert returned(await plan)["complete"] and not requests(app)


@pytest.mark.parametrize("state", ["blocked", "unavailable", "continue", ["ready"], None])
async def test_refusal_or_invalid_answer_cannot_approve_a_step(state):
    async with running(FIRST, SECOND, provider=chosen) as (app, _, plan):
        reply = await prompted(app)
        await app.raw(json.dumps(reply | {"state": state}))
        result = returned(await plan)
        assert not result["complete"] and len(app.steps()) == 4
        if state != "blocked":
            assert result["reason"] == "decision_unavailable"
            assert result["steps"][0]["decision_status"] == "unavailable"


@pytest.mark.parametrize("event", ["pause_resume", "disconnect", "stop", "timeout"])
async def test_in_flight_interruptions_stop_the_plan_promptly(monkeypatch, event):
    if event == "timeout":
        monkeypatch.setattr(remote_control, "DECISION_TIMEOUT", 0.1)
    async with running(FIRST, SECOND, provider=chosen) as (app, server, plan):
        reply = await prompted(app)
        if event == "disconnect":
            await app.drop_clients()
        elif event == "stop":
            await server.call_tool("stop", {})
        elif event == "pause_resume":
            await app.emit("paused", reason="mouse")
            await app.emit("resumed")
            await app.raw(json.dumps(reply | {"state": "ready"}))
        result = returned(await asyncio.wait_for(plan, 1))
        assert not result["complete"] and len(app.steps()) == 4 and len(requests(app)) == 1


@pytest.mark.parametrize("change", [{"localDecisionModel": False}, {"privateMode": True},
                                    {"decisionModel": "other"}, {"decisionProvider": "lmstudio"}])
@pytest.mark.parametrize("settings", [EXTERNAL, DECISIONS], ids=["ollama", "openai-decisions"])
async def test_live_setting_change_invalidates_a_delayed_reply(tmp_path, change, settings):
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(settings))
    async with running(FIRST, SECOND, provider=lambda: decision_provider(path)) as (app, _, plan):
        reply = await prompted(app)
        path.write_text(json.dumps(settings | change))
        await app.raw(json.dumps(reply | {"state": "ready"}))
        result = returned(await plan)
        assert result["reason"] == "decision_changed" and len(app.steps()) == 4


async def test_switch_during_a_loading_poll_neither_reuses_a_hint_nor_calls_a_second_provider(tmp_path):
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(EXTERNAL))
    async with running(FIRST, provider=lambda: decision_provider(path)) as (app, _, plan):
        reply = await prompted(app)
        await app.raw(json.dumps(reply))
        await until(lambda: len(app.steps()) == 5)
        path.write_text(json.dumps(EXTERNAL | {"decisionProvider": "lmstudio"}))
        await answer(app, READ, tree("status Export in progress"))
        result = returned(await plan)
        assert result["reason"] == "decision_changed" and len(requests(app)) == 1


@pytest.mark.parametrize("change", [{"privateMode": True}, {"localDecisionModel": False}, {"mcpEnabled": False}])
async def test_private_or_disabled_never_sends_a_request(tmp_path, change):
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(EXTERNAL | change))
    async with running(FIRST, provider=lambda: decision_provider(path)) as (app, _, plan):
        await initial(app)
        await answer(app, CLICK)
        await answer(app, READ, tree("status Done"))
        assert returned(await plan)["complete"] and not requests(app)
