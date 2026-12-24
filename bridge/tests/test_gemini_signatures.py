"""Gemini's thought signatures go back with its tool calls, or Google refuses the next call (issue 240).

Gemini 3 and 4 put ``extra_content.google.thought_signature`` on each tool call and answer HTTP 400 when a later
request sends the call without it. The fake endpoint below applies that rule, as Google did on 2026-12-20 for
gemini-3.1-flash-lite and gemini-4-neon; the live test checks Google itself.
"""

import json
import os
from dataclasses import replace
from functools import reduce
from typing import TypedDict, cast

import pytest

pytest.importorskip("openjiuwen")
# The OpenAI SDK's own copy of httpx, which its client is typed against.
pytest.importorskip("httpx2")

import httpx2  # noqa: E402
import openai  # noqa: E402
from openjiuwen.core.common.exception.errors import FrameworkError  # noqa: E402
from openjiuwen.core.foundation.llm import (AssistantMessage, AssistantMessageChunk, BaseMessage, Model, ToolCall,  # noqa: E402
                                           ToolMessage, UserMessage)

from openskydive_bridge import gemini_client  # noqa: E402
from openskydive_bridge.failure import reason_for  # noqa: E402
from openskydive_bridge.model_config import CLIENT_PROVIDER, ModelSettings, from_env  # noqa: E402
from openskydive_bridge.real_agent import RealAgent  # noqa: E402

LIVE = os.environ.get("VAYUN_LIVE") == "1"
LIVE_MODEL = os.environ.get("VAYUN_GEMINI_MODEL") or "gemini-3.1-flash-lite"
TOOLS = [{"type": "function", "function": {"name": "list_apps", "description": "Lists the apps on this computer.",
                                           "parameters": {"type": "object", "properties": {}}}}]
ASK = "Open Notepad. First call list_apps."
SIGNATURE = "ErYBCrMBAVjVB3vYhoZmMSFHeqtUsmWa1B9eR8jONhC74x"
CALL_ID = "call_565537142290554734"
MISSING = ("Function call is missing a thought_signature in functionCall parts. This is required for tools to work "
           "correctly, and missing thought_signature may lead to degraded model performance.")
RETIRED = "This model is no longer available to new users. Please use models/gemini-3.5-flash-lite."
# A JSON object as the fake endpoint reads and writes it.
JsonObject = dict[str, object]


class SentMessage(TypedDict, total=False):
    role: str
    tool_calls: list[JsonObject]


class SentRequest(TypedDict, total=False):
    """A chat request as the fake endpoint gets it, as far as the tests read it."""
    messages: list[SentMessage]
    stream: bool


def _call(signed: bool, number: int) -> JsonObject:
    """A tool call as Gemini's OpenAI-compatible endpoint sends it, in one piece and without an index."""
    call: JsonObject = {"id": f"{CALL_ID}{number}", "type": "function", "function": {"name": "list_apps", "arguments": "{}"}}
    return {**call, "extra_content": _signature(number)} if signed else call


def _signature(number: int) -> JsonObject:
    return {"google": {"thought_signature": f"{SIGNATURE}{number}"}}


class FakeGemini:
    """Answers as Google does: ``calls`` tool calls, one a reply, then text; 400 for a signed call sent back unsigned.

    With ``checks`` off it answers every request, to show what was sent back.
    """

    def __init__(self, signs: bool, calls: int, checks: bool) -> None:
        self.signs, self.calls, self.checks = signs, calls, checks
        self.sent: list[SentRequest] = []

    def handle(self, request: httpx2.Request) -> httpx2.Response:
        body = cast(SentRequest, json.loads(request.content))
        self.sent.append(body)
        calls = [c for m in body["messages"] if m["role"] == "assistant" for c in m.get("tool_calls") or []]
        if self.checks and self.signs and any(c.get("extra_content") != _signature(n) for n, c in enumerate(calls)):
            return httpx2.Response(400, json=[{"error": {"code": 400, "message": MISSING, "status": "INVALID_ARGUMENT"}}])
        done = len(calls) >= self.calls
        message = {"role": "assistant", "content": "Notepad is open."} if done else \
            {"role": "assistant", "content": None, "tool_calls": [_call(self.signs, len(calls))]}
        finish = "stop" if done else "tool_calls"
        if not body.get("stream"):
            return httpx2.Response(200, json={"id": "r", "object": "chat.completion", "created": 0, "model": "m",
                                             "choices": [{"index": 0, "message": message, "finish_reason": finish}]})
        chunk = {"id": "r", "object": "chat.completion.chunk", "created": 0, "model": "m",
                 "choices": [{"index": 0, "delta": message, "finish_reason": finish}]}
        return httpx2.Response(200, content=f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode(),
                              headers={"content-type": "text/event-stream"})


class RetiredGemini(FakeGemini):
    """Answers as Google did on 2026-12-23 for gemini-2.5-flash-lite and a new key: 404, the error inside a list."""

    def handle(self, request: httpx2.Request) -> httpx2.Response:
        return httpx2.Response(404, json=[{"error": {"code": 404, "message": RETIRED, "status": "NOT_FOUND"}}])


def _google(env_model: str, key: str) -> dict[str, str]:
    return {"VAYUN_PROVIDER": "google", "GEMINI_API_KEY": key, "VAYUN_MODEL": env_model}


def _model(settings: ModelSettings, fake: FakeGemini | None) -> Model:
    """The model as the agents build it; with ``fake``, its requests go to the fake instead of Google."""
    model = RealAgent(_google(settings.model, "k"))._model(settings)
    if fake is not None:
        client = openai.AsyncOpenAI(api_key="test", base_url=settings.api_base, max_retries=0,
                                    http_client=httpx2.AsyncClient(transport=httpx2.MockTransport(fake.handle)))
        model._client._create_async_openai_client = lambda timeout: client
    return model


async def _reply(model: Model, messages: list[BaseMessage], stream: bool) -> AssistantMessage:
    if not stream:
        return await model.invoke(messages, tools=TOOLS)
    chunks: list[AssistantMessageChunk] = [chunk async for chunk in model.stream(messages, tools=TOOLS)]
    return reduce(lambda total, chunk: total + chunk, chunks)


async def _after_tool_calls(model: Model, stream: bool, calls: int) -> AssistantMessage:
    """The model's answer once ``calls`` replies with tool calls are answered, each request carrying the calls back."""
    history: list[BaseMessage] = [UserMessage(content=ASK)]
    for _ in range(calls):
        reply = await _reply(model, history, stream)
        assert reply.tool_calls, "the model answered without calling list_apps"
        history += [AssistantMessage(content=reply.content or "", tool_calls=reply.tool_calls),
                    *(ToolMessage(content="Notepad, Calculator", tool_call_id=call.id) for call in reply.tool_calls)]
    return await _reply(model, history, stream)


@pytest.mark.parametrize("stream", [False, True], ids=["invoke", "stream"])
async def test_google_gets_each_tool_calls_signature_back(stream: bool) -> None:
    fake = FakeGemini(signs=True, calls=1, checks=True)
    answer = await _after_tool_calls(_model(from_env(_google("gemini-3.1-flash-lite", "k")), fake), stream, calls=1)
    assert answer.content == "Notepad is open."
    sent_back = fake.sent[1]["messages"][1]["tool_calls"]
    assert [call["extra_content"] for call in sent_back] == [_signature(0)]


async def test_only_the_newest_signatures_go_back_once_more_calls_were_made_than_are_kept(
        monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(gemini_client, "KEPT", 1)
    fake = FakeGemini(signs=True, calls=2, checks=False)
    await _after_tool_calls(_model(from_env(_google("gemini-3.1-flash-lite", "k")), fake), stream=True, calls=2)
    calls = [c for m in fake.sent[2]["messages"] if m["role"] == "assistant" for c in m["tool_calls"]]
    assert [call.get("extra_content") for call in calls] == [None, _signature(1)]


@pytest.mark.parametrize("stream", [False, True], ids=["invoke", "stream"])
async def test_a_call_google_sent_unsigned_goes_back_unsigned(stream: bool) -> None:
    fake = FakeGemini(signs=False, calls=1, checks=True)
    answer = await _after_tool_calls(_model(from_env(_google("gemini-2.5-flash", "k")), fake), stream, calls=1)
    assert answer.content == "Notepad is open."
    assert ["extra_content" in call for call in fake.sent[1]["messages"][1]["tool_calls"]] == [False]


@pytest.mark.parametrize("stream", [False, True], ids=["invoke", "stream"])
async def test_a_model_google_retired_fails_with_googles_explanation(stream: bool) -> None:
    fake = RetiredGemini(signs=False, calls=0, checks=False)
    with pytest.raises(FrameworkError) as failed:
        await _reply(_model(from_env(_google("gemini-2.5-flash-lite", "k")), fake), [UserMessage(content=ASK)], stream)
    assert RETIRED in reason_for(failed.value)


@pytest.mark.xfail(strict=True, raises=FrameworkError,
                   reason="openJiuwen's own OpenAI client drops Gemini's thought_signature (openJiuwen-ai/agent-core#78), "
                          "and Google's 400 comes back as FrameworkError. When this passes, openJiuwen keeps it: delete "
                          "gemini_client.py and this test.")
async def test_openjiuwens_own_client_sends_the_signature_back() -> None:
    fake = FakeGemini(signs=True, calls=1, checks=True)
    stock = replace(from_env(_google("gemini-3.1-flash-lite", "k")), client_provider=CLIENT_PROVIDER)
    answer = await _after_tool_calls(_model(stock, fake), stream=True, calls=1)
    assert answer.content == "Notepad is open."


@pytest.mark.live
@pytest.mark.skipif(not (LIVE and os.environ.get("GEMINI_API_KEY")),
                    reason="live run: set VAYUN_LIVE=1 and GEMINI_API_KEY")
async def test_google_answers_after_a_tool_call() -> None:
    # One test for both ways: openJiuwen keeps one HTTP client per process, bound to the first test's event loop.
    env = _google(LIVE_MODEL, os.environ["GEMINI_API_KEY"])
    model = RealAgent(env)._model(from_env(env))
    for stream in (False, True):
        answer = await _after_tool_calls(model, stream, calls=1)
        assert answer.content or answer.tool_calls


async def test_a_call_google_never_made_goes_with_googles_placeholder_signature() -> None:
    """A call the bridge put in the history itself (first_look.py) has no signature of Google's; Google answers 400
    for an unsigned call in the current turn and names this placeholder for such calls (thought-signatures FAQ)."""
    fake = FakeGemini(signs=True, calls=1, checks=False)
    model = _model(from_env(_google("gemini-3.1-flash-lite", "k")), fake)
    given = ToolCall(id="look01234", type="function", name="list_apps", arguments="{}")
    await _reply(model, [UserMessage(content=ASK), AssistantMessage(content="", tool_calls=[given]),
                         ToolMessage(content="Notepad, Calculator", tool_call_id="look01234")], stream=False)
    sent = fake.sent[0]["messages"][1]["tool_calls"]
    assert [call.get("extra_content") for call in sent] == [{"google": {"thought_signature": gemini_client.PLACEHOLDER}}]
    assert gemini_client.PLACEHOLDER == "skip_thought_signature_validator"
