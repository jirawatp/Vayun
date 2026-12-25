"""A client form belongs to one pending tool request on one app connection."""

import asyncio
from contextlib import asynccontextmanager
from typing import AsyncIterator, Awaitable, Callable
from uuid import uuid4

from .app_link import AppLink, AppUnavailable
from .remote_state import PAUSED, TaskView

Ask = Callable[[str], Awaitable[bool]]
FORM_TIMEOUT = 45.0  # Let the app take over before its own backstop fires.
IDENTITY = ("form_call", "task", "id", "challenge")
FORM_FIELDS = frozenset(("type", "question", *IDENTITY))


async def _reply(link: AppLink, identity: dict[str, str], decision: str) -> None:
    try:
        await link.send({"type": "form_result", **identity, "decision": decision})
    except AppUnavailable:
        pass  # A form never follows a connection to a new app.


class FormCall:
    def __init__(self, link: AppLink, ask: Ask):
        self.link = link
        self.ask = ask
        self.id = uuid4().hex
        self.owner = asyncio.current_task()
        # A handoff's first event can precede its acceptance. Don't ask until the task id is known.
        self.accepted: asyncio.Future[TaskView] = asyncio.get_running_loop().create_future()
        self.pending: asyncio.Task | None = None
        self.identity: dict[str, str] = {}

    def cancel(self) -> None:
        if self.pending is not None:
            self.pending.cancel()
            self.pending = None

    async def present(self, question: str) -> None:
        decision = "local"
        try:
            async with asyncio.timeout(FORM_TIMEOUT) as timeout:
                view = await asyncio.shield(self.accepted)
                if view.id == self.identity["task"] and not view.finished and view.phase != PAUSED:
                    answer = await self.ask(question)
                    if not timeout.expired() and not view.finished and view.phase != PAUSED:
                        decision = "allow" if answer is True else "skip"
        except (Exception, asyncio.CancelledError):
            # A missing, failed or timed-out client cannot grant permission. Never log its response.
            pass
        if self.pending is not asyncio.current_task():
            return  # Revoked, even if the SDK swallowed cancellation.
        if self.owner is not None and self.owner.cancelling():
            decision = "local"
        self.pending = None
        await _reply(self.link, self.identity, decision)


class Forms:
    def __init__(self, scrub: Callable[[str], str]):
        self._scrub = scrub
        self._calls: dict[str, FormCall] = {}

    @asynccontextmanager
    async def offer(self, link: AppLink, ask: Ask | None) -> AsyncIterator[FormCall | None]:
        if ask is None:
            yield None
            return
        call = FormCall(link, ask)
        self._calls[call.id] = call
        try:
            yield call
        finally:
            del self._calls[call.id]
            if call.pending is not None:
                call.cancel()
                # A tool was cancelled or stopped waiting. Fall back immediately on the same link.
                await _reply(link, call.identity, "local")

    async def receive(self, link: AppLink, message: dict) -> None:
        if message["type"] == "cancel_form":
            for call in self._calls.values():
                if call.link is link and call.identity.get("challenge") == message.get("challenge"):
                    call.cancel()
            return
        if not all(isinstance(message.get(k), str) and message[k].strip() for k in IDENTITY):
            return
        identity = {k: message[k] for k in IDENTITY}
        call = self._calls.get(identity["form_call"])
        question = message.get("question")
        if (call is None or call.link is not link or message.keys() != FORM_FIELDS
                or not isinstance(question, str) or not question.strip()):
            await _reply(link, identity, "local")
            return
        if call.identity.get("challenge") == identity["challenge"]:
            return
        # Only the latest question can be live. Keep reading the app socket while a user decides.
        call.cancel()
        call.identity = identity
        call.pending = asyncio.create_task(call.present(self._scrub(question)))
