"""MCP visual choices on a scripted window. No screen, provider or real input."""

import asyncio
import base64
import json
from pathlib import Path

import pytest

pytest.importorskip("mcp")

from openskydive_bridge import plan_runner
from openskydive_bridge.decision_model import BUILTIN, DecisionChoice

from .fake_app import until
from .mcp_reference import remote_control
from .mcp_reference.mcp_server import decision_provider
from .test_mcp_plan import CLICK, FIRST, NEXT, READ, SECOND, answer, args, initial, running, tree
from .test_mcp_server import returned
from .test_window_frames import png


FIXTURE = Path(__file__).parents[2] / "protocol/mcp-vision.jsonl"
REQUEST, RESPONSE = map(json.loads, FIXTURE.read_text(encoding="utf-8").splitlines())
IMAGE = 'computer.app("Notes").read(view="image")'
HEADER = ('Window 0: "Private title", App: "Notes"; computer.app(\'instance:B:20\').read(window=0).\n'
          'Image: Window 0\nImage note (Window 0): Window state (independent samples during capture): '
          'onScreen=true; ownerForeground=false.')
CAPTION = 'Image 1.1\nImage: window 300x200 px\nWindow reference: 0\nDisplayed pixels from top-left (x right, y down).'
PNG = {"type": "image", "mimeType": "image/png", "data": base64.b64encode(png()).decode()}
ONE = {**FIRST, "expect": {"kind": "tree_text", "text": "text One chosen"}}


def visual():
    return DecisionChoice("ollama", "fixture", vision=True)


def stage(first=ONE, second=SECOND):
    return {"kind": "choose", "goal": REQUEST["goal"], "options": [
        {"when": option["when"], "action": action} for option, action in zip(REQUEST["options"], [first, second])
    ]}


async def image(app, header=HEADER, caption=CAPTION, images=(PNG,), **kwargs):
    await until(lambda: app._step_senders)
    request = app.received[-1]
    assert request["type"] == "plan_step" and request["code"] == IMAGE
    blocks = [{"type": "text", "text": header}, {"type": "text", "text": caption}, *images]
    await app.answer_step(request["id"], content=blocks, **kwargs)
    return request["id"]


async def ask(app, index=0):
    step = await image(app)
    requests = lambda: [r for r in app.received if r["type"] == "vision_check"]
    await until(lambda: len(requests()) > index)
    request = requests()[index]
    assert request["task"] == app.task and request["step"] == step
    return request, {**RESPONSE, "task": app.task, "id": request["id"]}


async def test_only_one_preplanned_action_can_run_after_rechecking_a_stable_window_and_target():
    async with running(stage(), provider=visual) as (app, server, plan):
        await initial(app)
        request, response = await ask(app)
        assert request == {**REQUEST, "task": app.task, "step": app.steps()[-1][0], "id": request["id"]}
        assert not returned(await server.call_tool("run_plan", args(FIRST, label="other")))["complete"]
        for patch in [{"id": "wrong"}, {"type": "decision_result", "state": "ready"}, {"task": "other"}]:
            await app.raw(json.dumps(response | patch | {"choice": 1}))
        await app.raw(json.dumps(response))
        await image(app, caption=CAPTION.replace("1.1", "4.2"))
        await answer(app, READ, tree())
        await answer(app, NEXT)
        await answer(app, READ, tree("text Two chosen\n4 status Saved"))
        result = returned(await plan)
        assert result["complete"] and result["verified"] == 1
        assert result["steps"] == [{"kind": "click", "choice": 2, "result": "ok", "local_status": "ready"}]
        assert [code for _, _, code in app.steps()][2:] == [IMAGE, IMAGE, READ, NEXT, READ]
        assert not any(r["type"] == "decision_check" for r in app.received)
        for value in [REQUEST["goal"], "Private title", PNG["data"], "Two chosen"]:
            assert value not in json.dumps(result)
        retry = returned(await server.call_tool("run_plan", args(stage())))
        assert "Duplicate" in retry["note"]


async def test_an_absent_alternative_is_allowed_but_cannot_be_chosen():
    missing = {**ONE, "element": 40}
    for number in (1, 2):
        async with running(stage(missing), provider=visual) as (app, _, plan):
            await initial(app)
            _, response = await ask(app)
            await app.raw(json.dumps(response | {"choice": number}))
            await image(app)
            if number == 2:
                await answer(app, READ, tree())
                await answer(app, NEXT)
                await answer(app, READ, tree("text Two chosen"))
            assert returned(await plan)["complete"] is (number == 2)
            assert all("element(40)" not in code for _, _, code in app.steps())


async def test_multiple_stages_choose_different_targets_with_independent_checks():
    async with running(stage(), stage(), provider=visual) as (app, _, plan):
        await initial(app)
        previous = tree()
        for index, (click, label) in enumerate([(CLICK, "One"), (NEXT, "Two")]):
            request, response = await ask(app, index)
            await app.raw(json.dumps(response | {"choice": index + 1}))
            await image(app)
            await answer(app, READ, previous)
            await answer(app, click)
            previous = tree(f"text {label} chosen")
            await answer(app, READ, previous)
        result = returned(await plan)
        assert result["complete"] and [s["choice"] for s in result["steps"]] == [1, 2]


@pytest.mark.parametrize("patch", [
    {"choice": False}, {"choice": True}, {"choice": None}, {"choice": "2"}, {"choice": 1.0},
    {"choice": 3}, {"choice": -1}, {"choice": {"kind": "click"}}, {"choice": [1]},
    {"choice": 1, "code": "other"}, {"choice": 1, "allow": True}, {"choice": 0},
])
async def test_abstention_invalid_or_extended_responses_end_the_plan_without_acting(patch):
    async with running(stage(), FIRST, provider=visual) as (app, _, plan):
        await initial(app)
        _, response = await ask(app)
        await app.raw(json.dumps(response | patch))
        result = returned(await asyncio.wait_for(plan, 2))
        assert not result["complete"] and result["verified"] == 0
        assert result["reason"] == ("vision_abstained" if type(patch["choice"]) is int and patch["choice"] == 0
                                    else "vision_unavailable")
        assert len(app.steps()) == 3


@pytest.mark.parametrize("provider,mode", [
    (visual, "dry"), (visual, "guide"), (lambda: None, "act"), (lambda: BUILTIN, "act"),
    (lambda: DecisionChoice("ollama", "fixture"), "act"),
])
async def test_offline_disabled_dry_and_guide_never_request_a_picture_or_run_a_prefix(provider, mode):
    async with running(FIRST, stage(), provider=provider, mode=mode) as (app, _, plan):
        assert returned(await plan)["reason"] == "vision_disabled" and not app.steps()


@pytest.mark.parametrize("change", [
    {"privateMode": True}, {"mcpEnabled": False}, {"localDecisionModel": False},
    {"decisionVision": False}, {"decisionVision": 1}, {"decisionVision": "true"}, {"decisionProvider": "builtin"},
])
async def test_only_an_explicit_visual_setting_can_capture(tmp_path, change):
    settings = {"mcpEnabled": True, "localDecisionModel": True, "decisionVision": True, "privateMode": False,
                "decisionProvider": "ollama", "decisionModel": "fixture"}
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(settings))
    assert decision_provider(path) == visual()
    path.write_text(json.dumps(settings | change))
    async with running(stage(), provider=lambda: decision_provider(path)) as (app, _, plan):
        assert returned(await plan)["reason"] == "vision_disabled" and not app.steps()


@pytest.mark.parametrize("change", [{"decisionProvider": "openai"}, {"decisionModel": "alternate-model"}])
async def test_switching_openai_api_or_model_invalidates_the_pending_choice(tmp_path, change):
    settings = {"mcpEnabled": True, "localDecisionModel": True, "privateMode": False,
                "decisionProvider": "openai-decisions", "decisionModel": "gpt-6-luna", "decisionAddress": ""}
    path = tmp_path / "settings.json"
    path.write_text(json.dumps(settings))
    async with running(stage(), provider=lambda: decision_provider(path)) as (app, _, plan):
        assert returned(await plan)["reason"] == "vision_disabled" and not app.steps()
    settings["decisionVision"] = True
    path.write_text(json.dumps(settings))
    async with running(stage(), provider=lambda: decision_provider(path)) as (app, _, plan):
        await initial(app)
        request, response = await ask(app)
        assert request == {**REQUEST, "task": app.task, "step": app.steps()[-1][0], "id": request["id"]}
        path.write_text(json.dumps(settings | change))
        assert decision_provider(path) is not None
        await app.raw(json.dumps(response))
        assert returned(await asyncio.wait_for(plan, 2))["reason"] == "decision_changed"
        assert len(app.steps()) == 3 and app.steps()[-1][-1] == IMAGE


@pytest.mark.parametrize("invalid", [
    [FIRST, stage(FIRST)], [stage()] * 5, [FIRST, stage({**ONE, "kind": "type", "text": "broken\nline"})],
    [FIRST, stage({**ONE, "kind": "type"})], [FIRST, stage({**ONE, "kind": "key"})],
    [FIRST, stage({**ONE, "kind": "scroll"})], [FIRST, stage({**ONE, "label": " "})],
    [FIRST, stage({**ONE, "kind": "type", "text": "table"})],
    [stage({**ONE, "kind": "key", "text": "chart"})], [stage() | {"goal": " " }], [stage() | {"goal": "a\nb"}],
    [stage() | {"options": [stage()["options"][0]] * 2}],
])
async def test_preflight_every_option_before_any_input_or_image(invalid):
    async with running(*invalid, provider=visual) as (app, _, plan):
        assert not returned(await plan)["complete"] and not app.steps()


@pytest.mark.parametrize("bad", [
    {"header": HEADER.replace("onScreen=true", "onScreen=false")},
    {"header": HEADER.replace("Notes", "Other")}, {"header": HEADER.replace("Window 0", "Window 2")},
    {"header": HEADER.replace("Image: Window 0", "Image: desktop")},
    {"caption": CAPTION.replace("reference: 0", "reference: 3")},
    {"caption": CAPTION.replace("window", "desktop")}, {"caption": CAPTION + "\nCoordinate mapping: stale"},
    {"images": ()}, {"images": (PNG, PNG)}, {"images": (PNG | {"data": ""},)},
    {"images": (PNG | {"mimeType": "image/jpeg"},)}, {"is_error": True}, {"note": "Not run"},
])
async def test_never_forward_a_missing_stale_or_ambiguous_window(bad):
    async with running(stage(), provider=visual) as (app, _, plan):
        await initial(app)
        await image(app, **bad)
        assert returned(await plan)["reason"] == "vision_window_unavailable"
        assert not any(r["type"] == "vision_check" for r in app.received)


@pytest.mark.parametrize("change", ["screen", "window", "tree", "label", "setting", "late_setting", "stop",
                                    "pause", "disconnect", "timeout", "cancel"])
async def test_old_replies_never_authorize_input_after_a_change(change, monkeypatch):
    selected = visual()
    if change == "timeout":
        monkeypatch.setattr(remote_control, "VISION_TIMEOUT", 0.12)
    async with running(stage(), provider=lambda: selected) as (app, server, plan):
        await initial(app)
        _, response = await ask(app)
        if change == "stop":
            await server.call_tool("stop", {})
        elif change == "disconnect":
            await app.drop_clients()
        elif change == "cancel":
            plan.cancel()
            await asyncio.gather(plan, return_exceptions=True)
            await app.raw(json.dumps(response))
            assert "Duplicate" in returned(await server.call_tool("run_plan", args(stage())))["note"]
            return
        elif change == "pause":
            await app.emit("paused", reason="mouse")
            await app.emit("resumed")
            await app.raw(json.dumps(response))
        elif change == "setting":
            selected = DecisionChoice("openai", "other", vision=True)
            await app.raw(json.dumps(response))
        elif change != "timeout":
            await app.raw(json.dumps(response))
            if change == "screen":
                await image(app, images=[PNG | {"data": base64.b64encode(png(301, 200)).decode()}],
                            caption=CAPTION.replace("300x", "301x"))
            elif change == "window":
                await image(app, header=HEADER.replace("Private title", "Other title"))
            else:
                await image(app)
                if change == "late_setting":
                    await until(lambda: app._step_senders)
                    selected = None
                await answer(app, READ, tree(second="Two alerts" if change == "label" else "Two",
                                            window=1 if change == "tree" else 0))
        assert not returned(await asyncio.wait_for(plan, 1))["complete"]
        assert all("click" not in code for _, _, code in app.steps())


async def test_a_positive_choice_never_replaces_the_app_check(monkeypatch):
    monkeypatch.setitem(plan_runner.TIMEOUTS, "tree_text", 0)
    async with running(stage(), ONE, provider=visual) as (app, _, plan):
        await initial(app)
        _, response = await ask(app)
        await app.raw(json.dumps(response))
        await image(app)
        await answer(app, READ, tree())
        await answer(app, NEXT)
        await answer(app, READ, tree("status Ready"))
        result = returned(await plan)
        assert not result["complete"] and result["steps"][0]["result"] == "check failed"
        assert [code for _, _, code in app.steps() if "click" in code] == [NEXT]


def test_key_names_must_match_a_whole_word_but_typed_text_is_still_protected():
    from .mcp_reference.mcp_plan import _safe_choices

    control = remote_control.RemoteControl(lambda: None)
    # "Tab" is a possible action in a dialog containing a table.
    assert _safe_choices(control, [stage({**ONE, "kind": "key", "text": "Tab"})])
    assert not _safe_choices(control, [stage({**ONE, "kind": "type", "text": "Tab"})])


def test_reject_images_over_the_same_pixel_limit_as_the_app():
    from types import SimpleNamespace
    from .mcp_reference.mcp_plan import _picture

    # Override header dimensions to test the early guard without allocating a huge bitmap.
    data = base64.b64decode(PNG["data"])
    changed = data[:16] + (4097).to_bytes(4, "big") + (4096).to_bytes(4, "big") + data[24:]
    result = SimpleNamespace(content=[
        {"type": "text", "text": HEADER}, {"type": "text", "text": CAPTION.replace("300x200", "4097x4096")},
        PNG | {"data": base64.b64encode(changed).decode()},
    ])
    assert _picture(result, "Notes", "0") is None
