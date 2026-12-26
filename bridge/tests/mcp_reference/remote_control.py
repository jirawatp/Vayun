"""Runs and follows tasks in the Vayun app on behalf of another agent."""

import asyncio
import os
from contextvars import Context
from dataclasses import dataclass
from typing import Any, Awaitable, Callable, Mapping
from uuid import uuid4

from openskydive_bridge.path_redaction import without_paths
from openskydive_bridge.protocol import MODES
from openskydive_bridge.redact import Redactor, scrub_tree

from .app_link import AppLink, AppUnavailable, is_event, is_reply, is_step_answer
from .mcp_forms import Ask, Forms
from .remote_state import DONE, FAILED, STOPPED, WORKING, RemoteState, TaskView

ACCEPT_TIMEOUT = 5.0
WAIT_TIMEOUT = 600.0
DECISION_TIMEOUT = 1.8
VISION_TIMEOUT = 9.0
DECISIONS = ("loading", "blocked", "ready", "unknown", "unavailable")
BUSY = "Vayun is busy with another task"
NO_ANSWER = "Vayun did not answer in time; check the app"
NO_TEXT = "Say what the task is."
STILL_RUNNING = "Still running. Call task_status to check on it, or stop to end it."
IDLE = {"phase": "idle"}
NOT_DRIVING = "No task is being driven. Call begin first."
NO_STEP_ANSWER = "Vayun did not answer this step in time. Call task_status to see where the task is, or stop."
# The bridge's word for a step's fate, as the calling agent reads it; the user ended a stopped task.
STEP_OUTCOMES = {"ran": "ran", "not_run": "not_run", "stopped": "stopped_by_user", "failed": "failed", "no_task": "no_task"}
ENDED_AS = {STOPPED: "stopped_by_user", FAILED: "failed", DONE: "no_task"}


@dataclass(frozen=True)
class StepResult:
    """One step of a driven task: what became of it, and what the desktop showed, if it ran."""

    status: dict[str, Any]
    content: tuple[Mapping[str, Any], ...] = ()
    step_id: str = ""  # Internal observation binding. Never included in an MCP tool result.


class Busy(RuntimeError):
    """The app did not take the task up because another one is running."""

    def __init__(self) -> None:
        super().__init__(BUSY)


class Rejected(RuntimeError):
    """The app did not take the task up, for a reason other than being busy."""

    def __init__(self, reason: str) -> None:
        super().__init__(f"Vayun did not take the task: {reason}")


class NoAnswer(RuntimeError):
    """The app neither accepted nor rejected the task in time."""

    def __init__(self) -> None:
        super().__init__(NO_ANSWER)


class BadRequest(ValueError):
    """The request cannot be sent as it is."""


def _usable(reply: dict[str, Any]) -> bool:
    """An acceptance is only an answer if it names the task."""
    return reply["type"] != "accepted" or isinstance(reply.get("task"), str)


def _checked_mode(mode: str) -> str:
    if mode not in MODES:
        raise BadRequest(f"Unknown mode {mode!r}. Use act, dry or guide.")
    return mode


# What an event is and what it belongs to: matched by the bridge, never text. A scrub that takes the user's name
# out wherever it shows would turn {"type": "done"} into {"type": "~"} on a machine whose user is "done".
PROTOCOL_FIELDS = frozenset({"dir", "type", "task", "id"})


def _texts_scrubbed(event: dict[str, Any], scrub: Callable[[str], str]) -> dict[str, Any]:
    return {name: value if name in PROTOCOL_FIELDS else scrub_tree(value, scrub) for name, value in event.items()}


def for_caller(redactor: Redactor) -> Callable[[str], str]:
    """Text as the calling agent, and so its model provider, may get it: no key (the bridge already took out the
    ones it knows) and no user's folder or other local path."""
    return lambda text: without_paths(redactor.scrub(text))


class RemoteControl:
    """Keeps one link to the app, follows its events, and sends it requests.

    The link is opened on first use and again after the app has gone away.
    """

    def __init__(
        self,
        connect: Callable[[], Awaitable[AppLink]],
        *,
        accept_timeout: float = ACCEPT_TIMEOUT,
        wait_timeout: float = WAIT_TIMEOUT,
        scrub: Callable[[str], str] | None = None,
    ):
        self.state = RemoteState()
        self._scrub = scrub or for_caller(Redactor.from_env(os.environ))
        self._forms = Forms(self._scrub)
        self._connect = connect
        self._accept_timeout = accept_timeout
        self._wait_timeout = wait_timeout
        self._link: AppLink | None = None
        self._reply: dict[str, Any] | None = None
        self._driven: TaskView | None = None
        self._driven_mode = ""
        self._awaited: dict[str, dict[str, Any] | None] = {}
        self._decision: tuple[str, str, str] | None = None
        self._hint: str | int | None = None
        self._following: asyncio.Task | None = None
        self._changed = asyncio.Condition()
        self._connecting = asyncio.Lock()
        self._starting = asyncio.Lock()

    @property
    def connected(self) -> bool:
        return self._link is not None and not self._link.closed

    async def run_task(self, text: str, mode: str = "act", wait: bool = True, *, ask: Ask | None = None) -> dict[str, Any]:
        _checked_mode(mode)
        if not text.strip():
            raise BadRequest(NO_TEXT)
        link = await self._linked()
        async with self._forms.offer(link, ask if wait else None) as form:
            async with self._starting:
                fields = {"form_call": form.id} if form else {}
                view = await self._start(link, "run_task", text.strip(), mode, **fields)
            if form:
                form.accepted.set_result(view)
            return await self._outcome(view) if wait else view.as_dict()

    async def begin(self, text: str, mode: str) -> dict[str, Any]:
        """Claim the overlay for a task this agent drives itself, one act at a time."""
        _checked_mode(mode)
        if not text.strip():
            raise BadRequest(NO_TEXT)
        async with self._starting:
            view = await self._start(await self._linked(), "begin", text.strip(), mode)
        self._driven = view
        self._driven_mode = mode
        return {"task": view.id, "mode": mode, "phase": view.phase}

    async def act(self, title: str, code: str, *, ask: Ask | None = None,
                  plan_risk: bool | None = None) -> StepResult:
        """Send one step to the driven task and wait for what became of it."""
        view = self._driven_view()
        if view.finished:
            return StepResult(self._step_status(view, ENDED_AS.get(view.phase, "failed"), "", is_error=False))
        # A batch may not migrate to a newly opened app connection.
        link = await self._linked() if plan_risk is None else self._link
        if link is None or link.closed:
            raise AppUnavailable()
        async with self._forms.offer(link, ask) as form:
            step: dict[str, Any] = {"title": title, "code": code}
            if plan_risk is not None:
                # An older app must refuse this request, never run it without the risk marker.
                step["risky"] = plan_risk
            if form:
                form.accepted.set_result(view)
                step["form_call"] = form.id
            answer = await self._step_answer(link, view, step)
        if answer is not None:
            return self._answered(view, answer)
        if view.finished:
            return StepResult(self._step_status(view, ENDED_AS.get(view.phase, "failed"), "", is_error=False))
        return StepResult(self._step_status(view, "no_answer", NO_STEP_ANSWER, is_error=False))

    async def _step_answer(self, link: AppLink, view: TaskView, step: dict[str, Any]) -> dict[str, Any] | None:
        """The bridge's answer to this step; None if the task ended (a closed link loses it) or time ran out."""
        step_id = uuid4().hex
        self._awaited[step_id] = None
        try:
            kind = "plan_step" if "risky" in step else "step"
            await link.send({"type": kind, "task": view.id, "id": step_id, **step})
            await self._until(
                lambda: self._awaited[step_id] is not None or link.closed or view.finished, self._wait_timeout
            )
            return self._awaited[step_id]
        finally:
            del self._awaited[step_id]

    def _answered(self, view: TaskView, answer: Mapping[str, Any]) -> StepResult:
        outcome = STEP_OUTCOMES.get(str(answer.get("outcome")), "failed")
        blocks = answer.get("content")
        content = tuple(b for b in blocks if isinstance(b, dict)) if isinstance(blocks, list) else ()
        # The note is the bridge's word on the step; what the step returned is what the caller asked to see.
        note = self._scrub(answer["note"]) if isinstance(answer.get("note"), str) else ""
        return StepResult(self._step_status(view, outcome, note, is_error=answer.get("is_error") is True),
                          content, answer["id"])

    async def decision_check(self, view: TaskView, step: str, labels: list[str], remaining: float) -> str:
        if not 1 <= len(labels) <= 4 or any(self._scrub(label) != label for label in labels):
            return "unknown"
        result = await self._ask_model(view, step, "decision", {"labels": labels}, min(remaining, DECISION_TIMEOUT))
        return result if isinstance(result, str) else "unavailable"

    def can_choose(self, view: TaskView) -> bool:
        return self._driven_mode == "act" and self._driven is view

    def safe_description(self, text: str) -> bool:
        return bool(text.strip()) and text.isprintable() and self._scrub(text) == text

    async def vision_check(self, view: TaskView, step: str, goal: str, options: list[dict]) -> int:
        """The app already has the window picture. Only send the descriptions and action kinds."""
        if not self.can_choose(view) or not self.safe_description(goal) or not 2 <= len(options) <= 6:
            return -1
        choices = [{"kind": o["action"]["kind"], "when": o["when"]} for o in options]
        if not all(self.safe_description(o["when"]) for o in choices):
            return -1
        result = await self._ask_model(view, step, "vision", {"goal": goal, "options": choices}, VISION_TIMEOUT)
        return result if type(result) is int and 0 <= result <= len(choices) else -1

    async def _ask_model(self, view: TaskView, step: str, kind: str, fields: dict, timeout: float) -> str | int | None:
        """Ask on the owning connection only. Never reopen a lost link or retry a paid call."""
        link = self._link
        epoch = view.interruptions

        def interrupted() -> bool:
            return (not self.connected or self._link is not link or self._driven is not view
                    or self.state.current is not view or view.phase != WORKING or view.interruptions != epoch)

        if link is None or interrupted() or not step or self._decision is not None or timeout <= 0:
            return None
        identity = uuid4().hex
        self._decision = (kind + "_result", view.id, identity)
        try:
            async with asyncio.timeout(timeout):
                await link.send({"type": kind + "_check", "task": view.id, "id": identity, "step": step, **fields})
                async with self._changed:
                    await self._changed.wait_for(lambda: self._hint is not None or interrupted())
                return None if interrupted() else self._hint
        except (AppUnavailable, TimeoutError):
            return None
        finally:
            self._decision = self._hint = None

    async def finish(self, summary: str) -> dict[str, Any]:
        """End the driven task with this summary, shown to the user, and return its outcome."""
        view = self._driven_view()
        link = await self._linked()
        self._driven = None
        await link.send({"type": "finish", "task": view.id, "summary": summary})
        return await self._outcome(view)

    async def task_status(self) -> dict[str, Any]:
        await self._linked()
        return self._status()

    async def stop(self) -> dict[str, Any]:
        if self._driven is not None:
            self._driven.interruptions += 1
            if self._decision is not None:
                async with self._changed:
                    self._changed.notify_all()
        link = await self._linked()
        was_busy = self.state.busy
        await link.send({"type": "stop"})
        if was_busy:
            await self._until(lambda: not self.state.busy, self._accept_timeout)
        return self._status()

    async def set_mode(self, mode: str) -> dict[str, Any]:
        _checked_mode(mode)
        link = await self._linked()
        await link.send({"type": "set_mode", "mode": mode})
        return {"mode": mode}

    async def close(self) -> None:
        if self._link is not None:
            await self._link.close()
        if self._following is not None:
            await self._following

    def _driven_view(self) -> TaskView:
        if self._driven is None:
            raise BadRequest(NOT_DRIVING)
        return self._driven

    @staticmethod
    def _step_status(view: TaskView, outcome: str, note: str, *, is_error: bool) -> dict[str, Any]:
        status = {"task": view.id, "outcome": outcome, "phase": view.phase}
        if is_error:
            status["is_error"] = True
        if view.failure:
            status["failure"] = view.failure
        return {**status, "note": note} if note else status

    def _status(self) -> dict[str, Any]:
        return self.state.current.as_dict() if self.state.current else dict(IDLE)

    async def _start(self, link: AppLink, kind: str, text: str, mode: str, **fields: str) -> TaskView:
        """Ask the app to start a task; it answers with the task's id or a rejection."""
        self._reply = None
        await link.send({"type": kind, "text": text, "mode": mode, **fields})
        await self._until(lambda: self._reply is not None or link.closed, self._accept_timeout)
        reply, self._reply = self._reply, None
        if reply is None:
            raise AppUnavailable() if link.closed else NoAnswer()
        if reply["type"] == "rejected":
            raise Busy() if reply.get("reason") == "busy" else Rejected(str(reply.get("reason")))
        return self.state.accepted(reply["task"])

    async def _outcome(self, view: TaskView) -> dict[str, Any]:
        await self._until(lambda: view.finished, self._wait_timeout)
        result = view.as_dict()
        if not view.finished:
            return {**result, "outcome": "still_running", "note": STILL_RUNNING}
        phase = result.pop("phase")
        return {**result, "outcome": phase}

    async def _until(self, condition: Callable[[], bool], timeout: float) -> None:
        """Wait for the state to satisfy the condition, or for the time to run out."""
        async with self._changed:
            try:
                async with asyncio.timeout(timeout):
                    await self._changed.wait_for(condition)
            except TimeoutError:
                pass

    async def _linked(self) -> AppLink:
        async with self._connecting:
            if not self.connected:
                if self._following is not None:
                    await self._following
                self._link = await self._connect()
                # The socket outlives a tool. Never inherit the first caller's MCP request context.
                self._following = asyncio.create_task(self._follow(self._link), context=Context())
            return self._link

    async def _follow(self, link: AppLink) -> None:
        async for message in link.messages():
            if "dir" not in message and message.get("type") in ("ask_form", "cancel_form"):
                await self._forms.receive(link, message)
            else:
                await self._note(lambda: self._take(message))
            del message  # A step's screenshots need not live until the next message.
        await self._note(self.state.lost)

    def _take(self, message: dict[str, Any]) -> None:
        if message.get("type") in ("decision_result", "vision_result"):
            if self._decision != (message["type"], message.get("task"), message.get("id")) or self._hint is not None:
                return
            if message["type"] == "vision_result":
                value = message.get("choice")
                exact = message.keys() == {"type", "task", "id", "choice"}
                self._hint = value if exact and type(value) is int else -1
            elif message["type"] == "decision_result" and message.keys() == {"type", "task", "id", "state"}:
                state = message["state"]
                self._hint = state if state in DECISIONS else "unavailable"
        elif is_event(message):
            # Every text of a task (titles, question, reason, summary, failure) as the caller may get it.
            self.state.apply(_texts_scrubbed(message, self._scrub))
        elif is_step_answer(message):
            if message["id"] in self._awaited:
                self._awaited[message["id"]] = message
        elif is_reply(message) and _usable(message):
            if message["type"] == "accepted":
                self.state.accepted(message["task"])
            self._reply = message

    async def _note(self, change: Callable[[], None]) -> None:
        async with self._changed:
            change()
            self._changed.notify_all()
