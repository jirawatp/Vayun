"""A stand-in for the Vayun app's MCP socket, for tests."""

import asyncio
import json
from itertools import count

TOKEN = "5ec2e7"


async def until(condition, timeout=2):
    async with asyncio.timeout(timeout):
        while not condition():
            await asyncio.sleep(0.001)


class FakeApp:
    """Listens on a local port, checks the token, and plays the app's part.

    A good token is greeted with a hello line. A run_task is answered to its
    sender alone: rejected when a task is live, otherwise accepted with the id
    of the task the overlay starts. Tests drive everything after that.
    """

    def __init__(self, token=TOKEN, *, greeting='{"type":"hello"}', answers=True, accepts_before_thinking=False):
        self.token = token
        self.greeting = greeting
        self.answers = answers
        self.accepts_before_thinking = accepts_before_thinking
        self.received = []
        self.first_lines = []
        self.busy = False
        self.task = None
        self._ids = count(1)
        self._step_senders = {}
        self._clients = []
        self._server = None

    async def __aenter__(self):
        self._server = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        return self

    async def __aexit__(self, *error):
        await self.drop_clients()
        self._server.close()
        await self._server.wait_closed()

    @property
    def port(self):
        return self._server.sockets[0].getsockname()[1]

    @property
    def clients(self):
        return len(self._clients)

    async def _serve(self, reader, writer):
        try:
            first = await reader.readline()
            self.first_lines.append(first)
            if json.loads(first or b"{}").get("token") != self.token:
                return
            if self.greeting is not None:
                await self._tell(writer, self.greeting)
            self._clients.append(writer)
            while line := await reader.readline():
                message = json.loads(line)
                self.received.append(message)
                if message.get("type") in ("run_task", "begin") and self.answers:
                    await self._answer(writer)
                if message.get("type") in ("step", "plan_step"):
                    self._step_senders[message["id"]] = writer
                if message.get("type") == "stop" and self.busy:
                    self.busy = False
                    await self.emit("stopped")
        except (ConnectionError, asyncio.CancelledError):
            pass
        finally:
            if writer in self._clients:
                self._clients.remove(writer)
            writer.close()

    async def _answer(self, sender):
        if self.busy:
            await self._tell(sender, json.dumps({"type": "rejected", "reason": "busy"}))
        elif self.accepts_before_thinking:
            self._claim()
            await self._tell(sender, json.dumps({"type": "accepted", "task": self.task}))
            await self.emit("thinking")
        else:
            await self.begin()
            await self._tell(sender, json.dumps({"type": "accepted", "task": self.task}))

    async def _tell(self, writer, text):
        writer.write(text.encode() + b"\n")
        await writer.drain()

    async def raw(self, text):
        for writer in list(self._clients):
            await self._tell(writer, text)

    async def emit(self, kind, task=None, **fields):
        await self.raw(json.dumps({"dir": "event", "type": kind, "task": task or self.task, **fields}))

    def _claim(self):
        self.busy = True
        self.task = f"app-{next(self._ids)}"

    async def begin(self):
        self._claim()
        await self.emit("thinking")
        return self.task

    async def step(self, n, title):
        await self.emit("step", n=n, title=title, dry=False)

    async def done(self, summary, steps=0):
        self.busy = False
        await self.emit("done", summary=summary, steps=steps)

    def steps(self):
        """The steps received so far, as (id, title, code)."""
        return [(m["id"], m["title"], m["code"]) for m in self.received if m.get("type") in ("step", "plan_step")]

    async def answer_step(self, step_id, outcome="ran", content=(), is_error=False, note=""):
        """What the bridge says about a step, sent to that step's sender only, as the app does."""
        reply = {"dir": "reply", "type": "step_result", "id": step_id, "outcome": outcome,
                 "content": list(content), "is_error": is_error, "note": note}
        await self._tell(self._step_senders.pop(step_id), json.dumps(reply))

    async def drop_clients(self):
        for writer in list(self._clients):
            writer.close()
        await until(lambda: not self._clients)
