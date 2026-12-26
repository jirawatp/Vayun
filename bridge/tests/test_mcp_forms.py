"""Only a live MCP tool invocation can relay an app-initiated question to a client form."""

import asyncio
import inspect
import json
from pathlib import Path
from types import SimpleNamespace
from uuid import UUID

import pytest

pytest.importorskip("mcp")

from mcp import types

memory = pytest.importorskip("mcp.shared.memory")
create_connected_server_and_client_session = memory.create_connected_server_and_client_session
if "elicitation_callback" not in inspect.signature(create_connected_server_and_client_session).parameters:
    pytest.skip("This SDK has no elicitation callback", allow_module_level=True)

from .fake_app import FakeApp, TOKEN, until
from .mcp_reference import mcp_forms
from .mcp_reference.app_link import AppLink, Endpoint
from .mcp_reference.mcp_server import EVERY_TOOL_SET, _ask_user, build_server
from .mcp_reference.remote_control import RemoteControl

FIXTURES = Path(__file__).parents[2] / "protocol/mcp-forms.jsonl"
WIRE = {item["type"]: item for item in map(json.loads, FIXTURES.read_text(encoding="utf-8").splitlines())}
CLICK = {"title": "Click Save", "code": "app.element(2).click()"}


def serve(app, **options):
    remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, TOKEN)), **options)
    return build_server(remote, EVERY_TOOL_SET), remote


def challenge(app, **changes):
    message = app.received[-1]
    call = message["form_call"]
    assert UUID(call).hex == call
    return {**WIRE["ask_form"], "task": app.task, "form_call": call, **changes}


def results(app):
    return [sent for sent in app.received if sent["type"] == "form_result"]


async def test_legacy_form_requests_keep_the_correct_tool_id_and_url_only_clients_are_not_asked():
    received = []

    async def elicit(message, schema, related_request_id):
        assert "ขออนุญาต" in message and "อนุญาต" in schema["properties"]["allow"]["title"]
        received.append(related_request_id)
        return types.ElicitResult(action="accept", content={"allow": True})

    client = SimpleNamespace(capabilities=types.ClientCapabilities(elicitation={}))
    request = SimpleNamespace(session=SimpleNamespace(client_params=client, elicit=elicit), request_id=22)
    server = SimpleNamespace(get_context=lambda: SimpleNamespace(request_context=request))
    prompt = _ask_user(server)
    request.request_id = 23
    client.capabilities = types.ClientCapabilities(elicitation={"url": {}})
    assert _ask_user(server) is None
    assert await prompt("บันทึกแบบร่าง?") and received == [22]


@pytest.mark.parametrize(("action", "content", "decision"), [
    ("accept", {"allow": True}, "allow"),
    ("accept", {"allow": False}, "skip"),
    ("accept", {"allow": 1}, "skip"),
    ("accept", {"allow": "true"}, "skip"),
    ("accept", {"allow": True, "other": False}, "skip"),
    ("accept", {}, "skip"),
    ("decline", None, "skip"),
    ("cancel", None, "skip"),
])
async def test_only_an_explicit_yes_in_the_client_form_allows_one_step(action, content, decision):
    prompts = []

    async def answer(ctx, params):
        prompts.append(params)
        return types.ElicitResult(action=action, content=content)

    async with FakeApp() as app:
        server, remote = serve(app, scrub=lambda value: value.replace("placeholder", "[hidden]"))
        async with create_connected_server_and_client_session(server, elicitation_callback=answer) as client:
            tools = (await client.list_tools()).tools
            assert len(tools) == 9 and any(tool.name == "run_plan" for tool in tools)
            assert not any({"allow", "form_call", "decision", "challenge"} & t.inputSchema["properties"].keys()
                           for t in tools)
            await client.call_tool("begin", {"goal": "Save the draft"})
            assert "form_call" not in app.received[0]
            acting = asyncio.create_task(client.call_tool("act", CLICK))
            await until(app.steps)
            ask = challenge(app, question="Save placeholder?")
            await app.emit("confirm", id=ask["id"], question=ask["question"])
            await app.raw(json.dumps(ask))
            await until(lambda: results(app))
            assert results(app) == [{**WIRE["form_result"], "form_call": ask["form_call"],
                                     "task": app.task, "decision": decision}]
            assert len(prompts) == 1 and "Save [hidden]?" in prompts[0].message
            assert not any(t in prompts[0].message for t in ("placeholder", ask["form_call"], ask["challenge"]))
            schema = prompts[0].requestedSchema
            assert schema["required"] == ["allow"] and schema["properties"]["allow"]["type"] == "boolean"
            assert "default" not in schema["properties"]["allow"]
            assert not acting.done()
            await app.answer_step(app.steps()[0][0], "ran" if decision == "allow" else "not_run")
            assert not (await acting).isError
        await remote.close()


async def test_no_form_advertised_for_unsupported_clients_or_nonwaiting_handoffs():
    async def unused(ctx, params):
        pytest.fail("a detached task has no active tool in which to ask")

    async with FakeApp() as app:
        server, remote = serve(app)
        async with create_connected_server_and_client_session(server) as client:
            await client.call_tool("begin", {"goal": "Save"})
            acting = asyncio.create_task(client.call_tool("act", CLICK))
            await until(app.steps)
            assert "form_call" not in app.received[-1]
            await app.answer_step(app.steps()[0][0])
            await acting
            await client.call_tool("stop", {})
        async with create_connected_server_and_client_session(server, elicitation_callback=unused) as client:
            await client.call_tool("run_task", {"text": "Plan a task", "wait": False})
            assert app.received[-1] == {"type": "run_task", "text": "Plan a task", "mode": "act"}
        await remote.close()


@pytest.mark.parametrize("failure", ["error", "timeout"])
async def test_client_errors_and_timeouts_fall_back_to_the_app(monkeypatch, failure):
    async def unavailable(ctx, params):
        if failure == "timeout":
            await asyncio.sleep(0.2)
            return types.ElicitResult(action="accept", content={"allow": True})
        return types.ErrorData(code=-32601, message="Unavailable")

    monkeypatch.setattr(mcp_forms, "FORM_TIMEOUT", 0.03)
    async with FakeApp() as app:
        server, remote = serve(app)
        async with create_connected_server_and_client_session(server, elicitation_callback=unavailable) as client:
            await client.call_tool("begin", {"goal": "Inspect the draft"})
            acting = asyncio.create_task(client.call_tool("observe", {}))
            await until(app.steps)
            await app.raw(json.dumps(challenge(app)))
            await until(lambda: results(app))
            assert results(app)[0]["decision"] == "local"
            await app.answer_step(app.steps()[0][0], "not_run")
            assert not (await acting).isError
        await remote.close()


async def test_revocation_discards_a_late_accept_and_the_next_question_is_independent():
    asked, release = asyncio.Event(), asyncio.Event()

    async def answer(ctx, params):
        if not asked.is_set():
            asked.set()
            await release.wait()
            return types.ElicitResult(action="accept", content={"allow": True})
        return types.ElicitResult(action="decline")

    async with FakeApp() as app:
        server, remote = serve(app)
        async with create_connected_server_and_client_session(server, elicitation_callback=answer) as client:
            waiting = asyncio.create_task(client.call_tool("run_task", {"text": "Save the draft"}))
            await until(lambda: app.busy)
            ask = challenge(app)
            await app.raw(json.dumps(ask))
            await asyncio.wait_for(asked.wait(), 2)
            await app.raw(json.dumps(WIRE["cancel_form"]))
            await app.emit("thinking")
            await app.raw(json.dumps({**ask, "id": "c4", "challenge": "next"}))
            await app.emit("confirm", id="c4", question="Save again?")
            await until(lambda: remote.state.current.waiting_for == "Save again?")
            release.set()
            await until(lambda: results(app))
            assert [(r["id"], r["decision"]) for r in results(app)] == [("c4", "skip")]
            await app.done("No changes")
            assert not (await waiting).isError
        await remote.close()


async def test_tool_cancel_falls_back_even_when_the_client_ignores_cancellation():
    shown, canceled = asyncio.Event(), asyncio.Event()

    async def prompt(question):
        shown.set()
        try:
            await asyncio.Future()
        except asyncio.CancelledError:
            canceled.set()
            return True

    async with FakeApp() as app:
        _, remote = serve(app)
        await remote.begin("Save", "act")
        acting = asyncio.create_task(remote.act(**CLICK, ask=prompt))
        await until(app.steps)
        await app.raw(json.dumps(challenge(app)))
        await asyncio.wait_for(shown.wait(), 2)
        acting.cancel()
        with pytest.raises(asyncio.CancelledError):
            await acting
        await asyncio.wait_for(canceled.wait(), 2)
        await until(lambda: results(app))
        assert [r["decision"] for r in results(app)] == ["local"]
        assert not remote._forms._calls and not remote._awaited
        await remote.close()


async def test_handoff_can_receive_a_question_before_acceptance_but_not_approve_another_task():
    questions = []

    async def prompt(question):
        questions.append(question)
        return True

    async with FakeApp(answers=False) as app:
        _, remote = serve(app)
        task = asyncio.create_task(remote.run_task("Save", ask=prompt))
        await until(lambda: app.received)
        ask = challenge(app, task="app-7")
        await app.raw(json.dumps(ask))
        await app.emit("thinking", task="app-7")
        await until(lambda: remote.state.current is not None)
        assert not questions
        await app.raw('{"type":"accepted","task":"app-7"}')
        await until(lambda: results(app))
        await app.raw(json.dumps({**ask, "task": "foreign", "challenge": "another"}))
        await until(lambda: len(results(app)) == 2)
        assert [r["decision"] for r in results(app)] == ["allow", "local"]
        assert questions == [ask["question"]]
        await app.emit("done", task="app-7", summary="Saved")
        assert (await task)["outcome"] == "done"
        assert not remote._forms._calls
        await remote.close()


async def test_parallel_tools_keep_separate_form_callbacks_and_ignore_another_clients_call():
    questions = []

    async def first(question):
        questions.append(("first", question))
        return True

    async def second(question):
        questions.append(("second", question))
        return False

    async with FakeApp() as app:
        _, remote = serve(app)
        await remote.begin("Save", "act")
        one = asyncio.create_task(remote.act(**CLICK, ask=first))
        await until(app.steps)
        one_ask = challenge(app)
        two = asyncio.create_task(remote.act(**CLICK, ask=second))
        await until(lambda: len(app.steps()) == 2)
        two_ask = challenge(app, id="c4", challenge="next")
        assert one_ask["form_call"] != two_ask["form_call"]
        await app.raw(json.dumps({**one_ask, "form_call": "missing"}))
        await until(lambda: results(app))
        for i, ask in enumerate([two_ask, one_ask]):
            await app.raw(json.dumps(ask))
            await until(lambda: len(results(app)) == i + 2)
        assert [r["decision"] for r in results(app)] == ["local", "skip", "allow"]
        assert [name for name, _ in questions] == ["second", "first"]
        for step_id, *_ in app.steps():
            await app.answer_step(step_id)
        await asyncio.gather(one, two)
        await remote.close()


async def test_picture_and_broadcast_messages_never_open_forms_and_a_lost_link_withdraws_the_question():
    asked, canceled = asyncio.Event(), asyncio.Event()

    async def prompt(question):
        assert question == "Plain?"
        asked.set()
        try:
            await asyncio.Future()
        finally:
            canceled.set()

    async with FakeApp() as app:
        _, remote = serve(app)
        waiting = asyncio.create_task(remote.run_task("Save", ask=prompt))
        await until(lambda: app.busy)
        ask = challenge(app)
        await app.raw(json.dumps({**ask, "dir": "event"}))
        await app.raw(json.dumps({**ask, "preview": ""}))
        await until(lambda: results(app))
        assert not asked.is_set() and results(app)[0]["decision"] == "local"
        await app.raw(json.dumps({**ask, "challenge": "plain", "question": "Plain?"}))
        await asyncio.wait_for(asked.wait(), 2)
        await app.drop_clients()
        assert (await asyncio.wait_for(waiting, 2))["outcome"] == "lost"
        await asyncio.wait_for(canceled.wait(), 2)
        assert not remote._forms._calls and not remote.connected
        await remote.close()
