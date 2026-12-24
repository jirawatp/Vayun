"""ChatWire (a chat-completions server on this computer as the brain's model), against a fake server on 127.0.0.1."""
import asyncio
import json
import threading
from collections.abc import Callable, Iterator
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

pytest.importorskip("httpx", reason="httpx comes with the agent and the mcp and gpt-live extras")

from openskydive_bridge import live_brain
from openskydive_bridge.chat_wire import ChatWire, ConnectionClosedByModel, ModelNotRunning, ModelRefused
from openskydive_bridge.model_config import ConfigError
from .test_live_brain import ENV, SYSTEM, TOOLS, png, result

KEY = "fixture-key-0123456789"
LOOK = {"name": "look", "description": "Read a window.",
        "parameters": {"type": "object", "properties": {"app": {"type": "integer"}}, "required": ["app"]}}
OPENING = [{"role": "system", "content": "Be brief."}, {"role": "user", "content": "Read the calculator"}]
APPS = "app=2 'calculator' (running) · 1 window 'Calculator'"


# ---- the fake server ---------------------------------------------------------------------------------------------

def said(text: str) -> dict:
    return {"choices": [{"index": 0, "delta": {"role": "assistant", "content": text}}]}


def called(index: int, arguments: str, call_id: str | None = None, name: str | None = None) -> dict:
    head = {"id": call_id, "type": "function"} if call_id else {}
    function = {"name": name, "arguments": arguments} if name else {"arguments": arguments}
    return {"choices": [{"index": 0, "delta": {"tool_calls": [{"index": index, **head, "function": function}]}}]}


def ended(reason: str, tokens: int = 900) -> list[dict | str]:
    return [{"choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": reason}]},
            {"choices": [], "usage": {"prompt_tokens": tokens, "completion_tokens": 5}}, "[DONE]"]


def acted(call_id: str, name: str, tokens: int = 900, **args: object) -> list[dict | str]:
    return [called(0, json.dumps(args), call_id, name), *ended("tool_calls", tokens)]


def streamed(*events: dict | str) -> Callable[["Handler"], None]:
    def answer(handler: "Handler") -> None:
        handler.begin(200, "text/event-stream")
        handler.wfile.write(b": keepalive\n\n")
        for event in events:
            data = event if isinstance(event, str) else json.dumps(event, ensure_ascii=False)
            handler.wfile.write(f"data: {data}\n\n".encode())
    return answer


def refused(status: int, body: object, **headers: str) -> Callable[["Handler"], None]:
    def answer(handler: "Handler") -> None:
        handler.begin(status, "application/json", **headers)
        handler.wfile.write((body if isinstance(body, str) else json.dumps(body)).encode())
    return answer


class Handler(BaseHTTPRequestHandler):
    server: "Model"

    def log_message(self, *args: object) -> None:
        return

    def begin(self, status: int, kind: str, **headers: str) -> None:
        self.send_response(status)
        self.send_header("Content-Type", kind)
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()

    def do_POST(self) -> None:
        self.server.asked.append({"path": self.path, "key": self.headers.get("Authorization"),
                                  "body": json.loads(self.rfile.read(int(self.headers["Content-Length"])))})
        self.server.answers.pop(0)(self)


class Model(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), Handler)
        self.asked: list[dict] = []
        self.answers: list[Callable[[Handler], None]] = []

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.server_port}/v1"

    def will(self, *answers: Callable[[Handler], None]) -> None:
        self.answers += answers

    def bodies(self) -> list[dict]:
        return [a["body"] for a in self.asked]


@pytest.fixture
def server() -> Iterator[Model]:
    model = Model()
    thread = threading.Thread(target=model.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
    thread.start()
    yield model
    model.shutdown()
    model.server_close()


def env(base: str, **more: str) -> dict[str, str]:
    return {"VAYUN_API_BASE": base, "VAYUN_MODEL": "/weights/qwen4", "VAYUN_API_KEY": KEY, **more}


async def opened(server: Model, **more: str) -> ChatWire:
    wire = ChatWire(env(server.base, **more))
    await wire.open("Be brief.", (LOOK,))
    await wire.text("Read the calculator")
    return wire


def assert_grows(before: dict, after: dict) -> None:
    given = before["messages"]
    assert len(after["messages"]) > len(given) and after["messages"][:len(given)] == given
    assert {k: v for k, v in before.items() if k != "messages"} == {k: v for k, v in after.items() if k != "messages"}


# ---- only this computer ------------------------------------------------------------------------------------------

@pytest.mark.parametrize("base", [
    "", "https://openrouter.ai/api/v1", "http://127.0.0.1.example.com/v1", "http://localhost.example.com/v1",
    "http://127.0.0.1@example.com/v1", "http://127.0.0.1:80@example.com/v1", "http://me:pw@127.0.0.1/v1",
    "http://example.com/127.0.0.1", "http://example.com#@127.0.0.1", "http://0.0.0.0:18094/v1", "http://10.0.0.5/v1",
    "http://[2001:db8::1]/v1", "ftp://127.0.0.1/v1", "127.0.0.1:18094/v1", "http://127.0.0.1:port/v1",
    "http://example.com\\@127.0.0.1/v1"])
def test_an_address_off_this_computer_is_refused_in_a_sentence_without_repeating_it(base):
    with pytest.raises(ConfigError) as error:
        ChatWire(env(base))
    assert "VAYUN_API_BASE must be the address of a model server on this computer" in str(error.value)
    assert "example" not in str(error.value) and "pw" not in str(error.value)


@pytest.mark.parametrize("host", ["127.0.0.1", "127.0.0.2", "localhost", "LOCALHOST", "[::1]"])
def test_a_loopback_address_is_accepted(host):
    assert ChatWire(env(f"http://{host}:18094/v1")).model == "/weights/qwen4"


def test_a_missing_model_or_a_key_that_cannot_be_sent_is_named_without_the_key():
    with pytest.raises(ConfigError, match="Set VAYUN_MODEL"):
        ChatWire(env("http://127.0.0.1:1/v1", VAYUN_MODEL=" "))
    for key in ("secret\nline", "sécret"):
        with pytest.raises(ConfigError, match="VAYUN_API_KEY") as error:
            ChatWire(env("http://127.0.0.1:1/v1", VAYUN_API_KEY=key))
        assert key not in str(error.value)


async def test_localhost_is_reached_as_127_0_0_1_and_a_trailing_slash_is_fine(server):
    server.will(streamed(said("Done."), *ended("stop")))
    wire = ChatWire(env(f"http://localhost:{server.server_port}/v1/"))
    await wire.open("Be brief.", ())
    await wire.text("Hello")
    assert (await wire.reply(5)).text == "Done."
    assert server.asked[0]["path"] == "/v1/chat/completions"


async def test_a_redirect_is_not_followed(server):
    server.will(refused(307, "", Location=f"{server.base}/elsewhere"))
    wire = await opened(server)
    with pytest.raises(ModelRefused, match="307"):
        await wire.reply(5)
    assert len(server.asked) == 1


async def test_a_proxy_in_the_environment_is_not_used(server, monkeypatch):
    for name in ("HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"):
        monkeypatch.setenv(name, "http://127.0.0.1:9")
    for name in ("NO_PROXY", "no_proxy"):
        monkeypatch.delenv(name, raising=False)
    server.will(streamed(said("Done."), *ended("stop")))
    assert (await (await opened(server)).reply(5)).text == "Done."


# ---- one conversation that only grows ----------------------------------------------------------------------------

async def test_only_reply_asks_and_the_request_has_the_settings_measured_for_this_model(server):
    wire = await opened(server)
    assert server.asked == []
    server.will(streamed(said("Hel"), said("lo\n"), *ended("stop", tokens=1234)))
    reply = await wire.reply(5)
    assert (reply.text, reply.calls, reply.usd, reply.input_tokens) == ("Hello", [], 0.0, 1234)
    asked = server.asked[0]
    assert asked["path"] == "/v1/chat/completions" and asked["key"] == "Bearer " + KEY
    assert asked["body"] == {
        "model": "/weights/qwen4", "messages": OPENING, "tools": [{"type": "function", "function": LOOK}],
        "temperature": 0, "max_tokens": 2048, "max_pixels": 810000, "enable_thinking": False,
        "stream": True, "stream_options": {"include_usage": True}}


async def test_without_a_key_no_authorization_is_sent(server):
    server.will(streamed(said("Hi"), *ended("stop")))
    await (await opened(server, VAYUN_API_KEY="")).reply(5)
    assert server.asked[0]["key"] is None


async def test_every_request_starts_with_the_whole_request_before_it(server):
    jpeg = "/9j/4AAQ"
    server.will(streamed(said("Looking."), called(0, '{"ap', "a", "look"), called(0, 'p": 2}'),
                         called(1, '{"app": 3}', "b", "look"), *ended("tool_calls")),
                streamed(*acted("c", "look", app=2)), streamed(said("It shows 5."), *ended("stop")))
    wire = await opened(server)
    first = await wire.reply(5)
    assert first.calls == [{"id": "a", "name": "look", "args": {"app": 2}}, {"id": "b", "name": "look", "args": {"app": 3}}]
    await wire.output("a", "Window 0")
    await wire.output("b", "Window 1")
    await wire.picture(png(4, 4))
    await wire.reply(5)
    await wire.output("c", "Window 0")
    await wire.picture(jpeg)
    await wire.text("[STEERING] Use the other one")
    assert (await wire.reply(5)).text == "It shows 5."
    one, two, three = server.bodies()
    assert_grows(one, two)
    assert_grows(two, three)
    assert two["messages"][2:] == [
        {"role": "assistant", "content": "Looking.", "tool_calls": [
            {"id": "a", "type": "function", "function": {"name": "look", "arguments": '{"app": 2}'}},
            {"id": "b", "type": "function", "function": {"name": "look", "arguments": '{"app": 3}'}}]},
        {"role": "tool", "tool_call_id": "a", "content": "Window 0"},
        {"role": "tool", "tool_call_id": "b", "content": "Window 1"},
        {"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "data:image/png;base64," + png(4, 4)}}]}]
    assert three["messages"][-2]["content"][0]["image_url"]["url"] == "data:image/jpeg;base64," + jpeg


async def test_a_server_that_reports_no_usage_gives_no_token_count(server):
    server.will(streamed(said("Hi"), *[e for e in ended("stop") if "usage" not in e]))
    assert (await (await opened(server)).reply(5)).input_tokens == 0


async def test_opening_again_starts_a_new_conversation(server):
    server.will(streamed(said("Hi"), *ended("stop")))
    wire = await opened(server)
    await wire.close()
    await wire.open("Be brief.", (LOOK,))
    await wire.text("Read the calculator")
    await wire.reply(5)
    assert server.bodies()[0]["messages"] == OPENING


async def test_arguments_that_are_not_a_json_object_become_none(server):
    server.will(streamed(called(0, '{"app": ', "a", "look"), called(1, "[1]", "b", "look"), called(2, "", "c", "look"),
                         *ended("tool_calls")))
    assert [c["args"] for c in (await (await opened(server)).reply(5)).calls] == [{}, {}, {}]


async def test_a_call_without_an_id_gets_one_that_its_result_can_name(server):
    nameless = streamed(called(0, "{}", name="look"), *ended("tool_calls"))
    server.will(nameless, nameless, nameless)
    wire = await opened(server)
    ids = []
    for _ in range(2):
        ids.append((await wire.reply(5)).calls[0]["id"])
        await wire.output(ids[-1], "ok")
    await wire.reply(5)
    kept = [m["tool_calls"][0]["id"] for m in server.bodies()[2]["messages"] if m["role"] == "assistant"]
    assert kept == ids and len(set(ids)) == 2


async def test_a_line_separator_inside_the_answer_does_not_cut_it(server):
    server.will(streamed(said("one\u2028two\x85three"), *ended("stop")))
    assert (await (await opened(server)).reply(5)).text == "one\u2028two\x85three"


async def test_the_actions_of_a_reply_cut_at_its_limit_are_not_run(server):
    # A cut call may lack its last argument: "type" without its text would empty the field.
    server.will(streamed(said("Now"), called(0, '{"app": 2}', "a", "look"), *ended("length")),
                streamed(said("ok"), *ended("stop")))
    wire = await opened(server)
    reply = await wire.reply(5)
    assert (reply.text, reply.calls) == ("Now", [])
    await wire.text("Go on")
    await wire.reply(5)
    assert server.bodies()[1]["messages"][2:] == [{"role": "assistant", "content": "Now"},
                                                  {"role": "user", "content": "Go on"}]


# ---- failures ----------------------------------------------------------------------------------------------------

async def test_a_server_that_is_not_running_is_said_so_that_a_person_can_act(server):
    port = server.server_port
    wire = await opened(server)
    server.shutdown()
    server.server_close()
    with pytest.raises(ModelNotRunning) as error:
        await wire.reply(5)
    assert f"No model server answers at 127.0.0.1:{port}. Start it" in str(error.value)
    assert not live_brain._closed(error.value)


@pytest.mark.parametrize(("status", "body", "reason"), [
    (503, {"detail": "The model is loading."}, "The model is loading."),
    (500, {"error": {"message": "Out of memory", "type": "server_error"}}, "Out of memory"),
    (400, {"error": "Unknown model"}, "Unknown model"),
    (422, {"detail": [{"loc": ["body", "messages", 1], "msg": "Input should be valid", "input": "Read the calculator"}]},
     "Input should be valid"),
    (401, {"detail": f"Bad key {KEY}"}, "Bad key [redacted]")])
async def test_a_refusal_gives_the_servers_reason_and_is_not_tried_again(server, status, body, reason):
    server.will(refused(status, body))
    with pytest.raises(ModelRefused) as error:
        await (await opened(server)).reply(5)
    assert str(status) in str(error.value) and reason in str(error.value)
    assert "calculator" not in str(error.value) and KEY not in str(error.value)
    assert not live_brain._closed(error.value)


@pytest.mark.parametrize("body", [
    {"detail": "Cannot read: Read the calculator"}, {"error": {"message": "in: ...my secret diary entry of Monday..."}},
    {"detail": "Failed to load image from data:image/png;base64," + png(4, 4)}, {"detail": "bad call: 4111-1111-1111"},
    "<html>Read the calculator</html>", ["Read the calculator"], {"detail": {"input": "Read the calculator"}}])
async def test_a_reason_that_repeats_the_conversation_is_left_out(server, body):
    server.will(streamed(*acted("a", "look", text="4111-1111-1111")), refused(500, body))
    wire = await opened(server)
    await wire.reply(5)
    await wire.output("a", "Window: my secret diary entry of Monday, page 1")
    await wire.picture(png(4, 4))
    with pytest.raises(ModelRefused) as error:
        await wire.reply(5)
    assert str(error.value) == "The local model server refused the request (500)."


@pytest.mark.parametrize(("reason", "kept"), [
    ("Read the", False), ("failed: ...e calculator", False), ("failed: 打开微信给小明发一条明天见", False),
    ("Be brief and act on one window", True)])
async def test_a_short_quote_or_one_at_the_end_is_left_out_and_the_brains_own_prompt_is_no_secret(server, reason, kept):
    server.will(refused(500, {"detail": reason}))
    wire = ChatWire(env(server.base))
    await wire.open("Be brief and act on one window.", ())
    await wire.text("Read the calculator")
    await wire.text("打开微信给小明发一条明天见")
    with pytest.raises(ModelRefused) as error:
        await wire.reply(5)
    assert (reason in str(error.value)) == kept


@pytest.mark.parametrize("events", [
    [said("Hal")], [said("Hal"), {"error": {"message": "cannot fit the APC prefill memory budget"}}]])
async def test_an_answer_that_breaks_off_may_be_tried_again_and_leaves_no_turn(server, events):
    server.will(streamed(*events), streamed(said("Hi"), *ended("stop")))
    wire = await opened(server)
    with pytest.raises(ConnectionClosedByModel) as error:
        await wire.reply(5)
    assert live_brain._closed(error.value)
    assert ("memory budget" in str(error.value)) == (len(events) == 2)
    assert (await wire.reply(5)).text == "Hi"
    assert server.bodies()[0] == server.bodies()[1]


async def test_a_connection_dropped_without_an_answer_may_be_tried_again(server):
    server.will(lambda handler: None)
    with pytest.raises(ConnectionClosedByModel) as error:
        await (await opened(server)).reply(5)
    assert live_brain._closed(error.value)


def stalled(started: threading.Event, left: threading.Event) -> Callable[[Handler], None]:
    """Half an answer, then only keepalives until the client is gone."""
    def answer(handler: Handler) -> None:
        streamed(said("Hal"), called(0, '{"app": 2}', "a", "look"))(handler)
        started.set()
        try:
            while not left.wait(0.01):
                handler.wfile.write(b": keepalive\n\n")
        except OSError:
            left.set()
    return answer


async def test_a_stop_ends_the_request_at_once_and_leaves_no_turn(server):
    started, left = threading.Event(), threading.Event()
    server.will(stalled(started, left), streamed(said("Hi"), *ended("stop")))
    wire = await opened(server)
    asking = asyncio.create_task(wire.reply(60))
    assert await asyncio.to_thread(started.wait, 5)
    asking.cancel()
    with pytest.raises(asyncio.CancelledError):
        await asyncio.wait_for(asking, 1)
    assert await asyncio.to_thread(left.wait, 5)  # the server saw the client leave
    await wire.reply(5)
    assert server.bodies()[0] == server.bodies()[1]


async def test_a_reply_that_takes_too_long_is_a_timeout_and_the_request_ends(server):
    left = threading.Event()
    server.will(stalled(threading.Event(), left))
    with pytest.raises(TimeoutError):
        await (await opened(server)).reply(0.2)
    assert await asyncio.to_thread(left.wait, 5)


# ---- in the brain's seat -----------------------------------------------------------------------------------------

def seated(server: Model, start: bool = False) -> live_brain.LiveBrain:
    return live_brain.LiveBrain(ENV, wire=lambda: ChatWire(env(server.base)), start=start)


async def test_a_task_of_several_steps_with_a_picture_and_a_steering_message(server):
    server.will(streamed(*acted("m1", "click", app=2, title="Press the middle", at=[500, 500])),
                streamed(*acted("m2", "finish", answer="It shows 6.")))
    brain = seated(server, start=True)
    history = [SYSTEM, {"role": "user", "content": "Press 5"}]
    listed = (await brain.ask(history, TOOLS)).calls[0]
    history += result(listed["id"], APPS)
    looked = (await brain.ask(history, TOOLS)).calls[0]
    assert "full=True" in looked["args"]["code"] and server.asked == []  # the start's reads need no model call
    history += result(looked["id"], 'Window 0: "Calculator"\nTree: full\n1 button 5', png(1001, 501))
    clicked = (await brain.ask(history, TOOLS)).calls[0]
    assert "app.click(at=app.point((500, 250), window=0))" in clicked["args"]["code"]
    history += result(clicked["id"], "Action [dispatched]", png(1001, 502))
    history.append({"role": "user", "content": live_brain.STEERING + "Press 6 instead"})
    assert (await brain.ask(history, TOOLS)).text == "It shows 6."
    one, two = server.bodies()
    assert_grows(one, two)
    assert one["messages"][0] == {"role": "system", "content": live_brain.BRAIN_PROMPT}
    assert [t["function"]["name"] for t in one["tools"]] == [t["name"] for t in live_brain.BRAIN_TOOLS]
    assert [m["role"] for m in two["messages"][len(one["messages"]):]] == ["assistant", "tool", "user", "user"]
    assert two["messages"][-2]["content"][0]["image_url"]["url"].endswith(png(1001, 502))
    assert "Press 6 instead" in two["messages"][-1]["content"]
    assert brain.spent == 0


async def test_past_reopen_at_the_next_call_starts_a_new_conversation_from_a_record(server, monkeypatch):
    monkeypatch.setattr(live_brain, "REOPEN_AT", ChatWire.reopen_at, raising=False)
    server.will(streamed(*acted("m1", "look", tokens=ChatWire.reopen_at + 1, app=2)),
                streamed(said("Read the window; nothing pressed yet."), *ended("stop")),
                streamed(*acted("m2", "finish", answer="It shows 5.")))
    brain = seated(server)
    history = [SYSTEM, {"role": "user", "content": "Read the calculator"}]
    looked = (await brain.ask(history, TOOLS)).calls[0]
    history += result(looked["id"], "Window 0\nTree: full\n1 display 5", png(1001, 501))
    assert (await brain.ask(history, TOOLS)).text == "It shows 5."
    one, note, again = server.bodies()
    assert_grows(one, note)
    assert [m["role"] for m in again["messages"]] == ["system", "user", "user", "user"]
    assert "nothing pressed yet" in again["messages"][1]["content"]
    assert again["messages"][2]["content"][0]["type"] == "image_url"


async def test_the_brain_tries_a_broken_off_answer_once_more_and_a_refusal_not(server):
    server.will(streamed(said("Hal")), streamed(*acted("m1", "finish", answer="Done.")), refused(500, {"detail": "No"}))
    history = [SYSTEM, {"role": "user", "content": "Say done"}]
    assert (await seated(server).ask(history, TOOLS)).text == "Done."
    with pytest.raises(ModelRefused):
        await seated(server).ask(history, TOOLS)
    assert len(server.asked) == 3
