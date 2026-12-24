"""Stand-ins for the jiuwen agent's tests: a scripted model server and a driver connection that records calls."""

import asyncio
import json
import threading
import time
from contextlib import asynccontextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


CONTEXT_FULL = "This model's maximum context length is 128000 tokens. However, your messages resulted in 131072 tokens."


def tool_reply(*calls: tuple[str, dict]) -> dict:
    """A model reply that calls these tools in order."""
    return {
        "role": "assistant",
        "content": None,
        "tool_calls": [
            {"id": f"call_{i}", "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}
            for i, (name, args) in enumerate(calls)
        ],
    }


def text_reply(text: str) -> dict:
    return {"role": "assistant", "content": text}


class ScriptedModel:
    """An OpenAI-compatible endpoint that answers each request with the next reply of its script.

    ``delay`` holds every answer that long, for stops in the middle of a model call. ``window`` is the longest
    request, in bytes, that it reads: a longer one is refused as a provider refuses a conversation past its limit.
    """

    def __init__(self, replies: list[dict], delay: float = 0.0, *, max_bytes: int | None = None,
                 window: int | None = None):
        self.replies = list(replies)
        self.delay = delay
        self.requests: list[dict] = []
        self.sizes: list[int] = []
        owner = self

        class Handler(BaseHTTPRequestHandler):
            # Buffer small JSON replies with their headers. With the default unbuffered
            # writer, a client can see the headers before the body has been submitted.
            wbufsize = -1

            def log_message(self, *args: object) -> None:
                return

            def do_POST(self) -> None:
                size = int(self.headers["Content-Length"])
                owner.sizes.append(size)
                owner.requests.append(json.loads(self.rfile.read(size)))
                if max_bytes is not None and size > max_bytes:
                    self.send_error(413, "REQUEST ENTITY TOO LARGE")
                    return
                if window is not None and size > window:
                    self._answer(400, {"error": {"code": "context_length_exceeded", "message": CONTEXT_FULL}})
                    return
                time.sleep(owner.delay)
                message = owner.replies.pop(0) if owner.replies else text_reply("Done.")
                finish = "tool_calls" if message.get("tool_calls") else "stop"
                self._answer(200, {
                    "id": "scripted", "object": "chat.completion", "created": 0, "model": "m",
                    "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
                })

            def _answer(self, status: int, reply: dict) -> None:
                body = json.dumps(reply).encode()
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    self.wfile.flush()
                except OSError:
                    return  # the client hung up: a stopped run

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self._server.daemon_threads = True
        threading.Thread(target=self._server.serve_forever, daemon=True).start()

    @property
    def env(self) -> dict[str, str]:
        base = f"http://127.0.0.1:{self._server.server_port}/v1"
        # No run logs in the user's folder from tests; a test that wants them names a folder.
        # No local model either, whatever this machine has: a test that wants one puts in a stand-in.
        return {"VAYUN_PROVIDER": "custom", "VAYUN_API_BASE": base, "VAYUN_MODEL": "m",
                "VAYUN_RUN_LOGS": "off", "VAYUN_LOCATE": "off"}

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


class Turn:
    async def run(self, awaitable):
        return await awaitable


class Connection:
    """In place of the MCP connection to the driver: records each call and answers from ``answer``; the bridge's
    own resets of the worker (computer_use_reset at a task's end, a pause or a stop) are counted in ``resets``."""

    def __init__(self, answer=None, delay: float = 0.0):
        self.calls: list[tuple[str, dict]] = []
        self.resets = 0
        self.answer = answer or (lambda name, inputs: "ok")
        self.delay = delay
        self.session = None

    async def call(self, name: str, inputs: dict):
        from mcp.types import CallToolResult, TextContent

        if name == "computer_use_reset" and not inputs:
            self.resets += 1
            return CallToolResult(isError=False, content=[TextContent(type="text", text="Execution session reset.")])
        self.calls.append((name, dict(inputs)))
        await asyncio.sleep(self.delay)
        reply = self.answer(name, inputs)
        error = isinstance(reply, Exception)
        return CallToolResult(isError=error, content=[TextContent(type="text", text=str(reply))])

    @asynccontextmanager
    async def activity_turn(self):
        yield Turn()

    async def start(self) -> None:
        self.started = getattr(self, "started", 0) + 1

    async def cancel_current(self) -> None:
        return

    async def close(self) -> None:
        return
