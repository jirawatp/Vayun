"""Provider anthropic goes through openJiuwen's Anthropic client, whose requests carry prompt-cache markers
and ask the API to drop thinking blocks that computer-use's history rewrites made outdated.

Read off the wire from a stand-in Anthropic Messages server: the real agent runs a whole turn against it.
"""

import json
import threading
from collections.abc import Iterator
from dataclasses import replace
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

from openskydive_bridge import real_agent
from openskydive_bridge.model_config import DROP_OUTDATED_THINKING, THINKING_BINDING_BETA, resolve
from openskydive_bridge.real_agent import RealAgent

MESSAGE = {
    "id": "msg_stand_in", "type": "message", "role": "assistant", "model": "stand-in",
    "content": [{"type": "text", "text": "Done."}], "stop_reason": "end_turn", "stop_sequence": None,
    "usage": {"input_tokens": 1, "output_tokens": 1},
}


def _events() -> bytes:
    start = {**MESSAGE, "content": [], "stop_reason": None}
    events = [
        ("message_start", {"type": "message_start", "message": start}),
        ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Done."}}),
        ("content_block_stop", {"type": "content_block_stop", "index": 0}),
        ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None},
                           "usage": {"output_tokens": 1}}),
        ("message_stop", {"type": "message_stop"}),
    ]
    return b"".join(f"event: {name}\ndata: {json.dumps(data)}\n\n".encode() for name, data in events)


class _StandInMessages(BaseHTTPRequestHandler):
    requests: list[tuple[str, dict, dict]] = []

    def log_message(self, *args: object) -> None:
        return

    def do_POST(self) -> None:
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append((self.path, {k.lower(): v for k, v in self.headers.items()}, body))
        stream = bool(body.get("stream"))
        data = _events() if stream else json.dumps(MESSAGE).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream" if stream else "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@pytest.fixture
def messages_server() -> Iterator[tuple[str, list]]:
    _StandInMessages.requests = []
    server = HTTPServer(("127.0.0.1", 0), _StandInMessages)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_port}", _StandInMessages.requests
    server.shutdown()


async def _allow(title: str, code: str) -> bool:
    return True


def _marked(blocks) -> bool:
    return isinstance(blocks, list) and any(isinstance(b, dict) and "cache_control" in b for b in blocks)


async def _one_turn(address: str, model: str, monkeypatch) -> None:
    env = {"ANTHROPIC_API_KEY": "k-test", "VAYUN_PROVIDER": "anthropic", "VAYUN_MODEL": model}
    settings = replace(resolve("anthropic", model, env), api_base=address)
    monkeypatch.setattr(real_agent, "from_env", lambda _env: settings)
    agent = RealAgent(env)
    try:
        await agent.run("Where is the Chrome icon?", "c", lambda kind, data: None, _allow)
    finally:
        await agent.close()


async def test_claude_requests_mark_tools_system_and_conversation_for_caching(messages_server, monkeypatch):
    pytest.importorskip("computer_use_agent")
    address, requests = messages_server
    await _one_turn(address, "claude-sonnet-5-5", monkeypatch)

    path, headers, body = requests[0]
    assert path == "/v1/messages"
    assert "k-test" in (headers.get("x-api-key") or headers.get("authorization") or "")  # the SDK's own scheme
    assert body["model"] == "claude-sonnet-5-5"
    assert body["tools"] and "cache_control" in body["tools"][-1]
    assert _marked(body["system"])
    assert any(_marked(m.get("content")) for m in body["messages"])
    # computer-use rewrites earlier tool replies, so outdated thinking blocks are dropped, not refused
    assert body["thinking"] == DROP_OUTDATED_THINKING
    assert THINKING_BINDING_BETA in headers.get("anthropic-beta", "").split(",")


async def test_older_claude_models_get_no_thinking_setting(messages_server, monkeypatch):
    pytest.importorskip("computer_use_agent")
    address, requests = messages_server
    await _one_turn(address, "claude-haiku-4-5", monkeypatch)

    _, headers, body = requests[0]
    assert "thinking" not in body
    assert THINKING_BINDING_BETA not in headers.get("anthropic-beta", "")

