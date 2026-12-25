"""The agent of a task that another agent drives: it carries out each step that agent sends."""

import asyncio
import math
import re
from contextlib import AbstractAsyncContextManager
from dataclasses import dataclass, field, replace
from time import monotonic
from typing import Any, Callable, Mapping, Protocol

from .agent_port import Authorize, OnEvent
from .code_check import KNOWN, check
from .code_loop import Cut, Worker, limited, reset_when_held
from .drive_input import DriveInput, full_observation, may_drive_input, observation_target
from .drive_notice import Notice, inspect_notice
from .protocol import Outcome, StepAnswer

TOOL = "computer_use"
STOPPED = "The user stopped the task. Steps already taken are not undone."
FAILED = "The desktop helper failed. Something may have changed; look before going on."
NO_TASK = "No task is being driven. Call begin first."
VERIFY = "Verification required. Complete it yourself, then press Resume."
LIMIT = "Rate limit reached. Wait until the service allows requests, then press Resume."
LOOK = "Observe the same application again after the user resumes. Do not repeat the previous action."
_PARTIAL = re.compile(r"^[ \t]*Tree: *(?:diff|unchanged|unavailable)\b", re.I | re.M)


class Desktop(Protocol):
    """Runs computer-use code on the user's desktop."""

    def turn(self) -> AbstractAsyncContextManager[Any]:
        """The span in which one task uses the desktop's apps; its steps run inside it."""
        ...

    async def call(self, title: str, code: str) -> Mapping[str, Any]:
        """The computer_use tool's result as MCP sends it: ``content`` blocks and ``isError``."""
        ...

    async def close(self) -> None: ...


@dataclass(frozen=True)
class Driving:
    """What a session needs to let another agent drive: the desktop, and where step answers go."""

    desktop: Desktop
    answer: Callable[[StepAnswer], None]


@dataclass(frozen=True)
class _Step:
    id: str
    title: str
    code: str
    holds: int
    risky: bool


@dataclass(frozen=True)
class _Finish:
    summary: str


def _ran(step_id: str, result: Mapping[str, Any]) -> StepAnswer:
    blocks = result.get("content")
    content = tuple(block for block in blocks if isinstance(block, Mapping)) if isinstance(blocks, list) else ()
    return StepAnswer(step_id, "ran", content, is_error=result.get("isError") is True)


def _wait_message(seconds: int) -> str:
    unit = "second" if seconds == 1 else "seconds"
    return f"Rate limit reached. Wait {seconds} {unit}, then press Resume."


def _visible(answer: StepAnswer, *, full: bool) -> bool:
    if full and any(
        block.get("type") == "text" and isinstance(block.get("text"), str) and _PARTIAL.search(block["text"])
        for block in answer.content
    ):
        return False
    return not answer.is_error and any(
        (block.get("type") == "text" and isinstance(block.get("text"), str) and block["text"].strip())
        or (block.get("type") == "image" and isinstance(block.get("data"), str) and block["data"])
        for block in answer.content
    )


@dataclass
class Driver:
    """An AgentPort whose decisions come from outside, one step at a time, until it is told to finish."""

    driving: Driving
    pause_for_review: Callable[[str], None] | None = None
    _inputs: DriveInput = field(default_factory=DriveInput, init=False)
    _review: str | None = field(default=None, init=False)
    _review_app: str | None = field(default=None, init=False)
    _resume_at: float = field(default=0, init=False)
    _queue: asyncio.Queue = field(default_factory=asyncio.Queue)
    _current: _Step | None = None
    _worker: Worker = field(default_factory=Worker)  # the desktop's worker: reset on a pause or a stop between steps

    @property
    def current_step_id(self) -> str | None:
        """Only the step being authorized, never a later step already in the queue."""
        return self._current.id if self._current is not None else None

    def step(self, step_id: str, title: str, code: str, *, holds: int = 0, paused: bool = False,
             risky: bool = False) -> None:
        if self._review:
            # Do not retain a request made during a human handoff for execution after Resume.
            self.driving.answer(StepAnswer(step_id, "not_run", note=self._review))
            return
        if paused and may_drive_input(code):
            self.driving.answer(StepAnswer(step_id, "not_run", note="Paused. Observe after Resume before acting."))
            return
        self._queue.put_nowait(_Step(step_id, title, code, holds, risky))

    def _handoff(self, notice: Notice, target: str | None) -> str:
        self._inputs.uncertain()
        self._review_app = target
        wait = notice.retry_after or 0
        self._resume_at = monotonic() + wait
        self._review = VERIFY if notice.kind == "verification" else (_wait_message(wait) if wait else LIMIT)
        if self.pause_for_review is not None:
            self.pause_for_review(self._review)
        return f"{self._review} {LOOK}"

    def resume_blocked(self) -> str | None:
        """Only an explicit Resume can clear a review. A timer never resumes work."""
        remaining = math.ceil(self._resume_at - monotonic())
        return _wait_message(remaining) if self._review and remaining > 0 else None

    def resumed(self) -> None:
        self._review = None  # the input guard still requires a fresh observation

    def finish(self, summary: str) -> None:
        self._queue.put_nowait(_Finish(summary))

    async def run(self, query: str, conversation_id: str, on_event: OnEvent, authorize: Authorize) -> str:
        self._worker.set_reset(getattr(self.driving.desktop, "reset", None))
        # Code a step left running (a thread, another program) ends at a pause or a stop between steps too.
        watching = asyncio.ensure_future(reset_when_held(authorize, self._worker))
        try:
            async with self.driving.desktop.turn():
                summary = await self._follow(on_event, authorize)
        except asyncio.CancelledError:
            self._answer_rest("stopped", STOPPED)
            self._worker.clear_soon()  # a stop, which may have come before the watch above saw it
            raise
        except Exception:
            self._answer_rest("failed", FAILED)
            await self._worker.clear()
            raise
        finally:
            watching.cancel()
        self._answer_rest("no_task", NO_TASK)
        await self._worker.clear()  # the task ended: what its steps left running ends with it
        return self._worker.told(summary)

    async def close(self) -> None:
        """Join the stop's pending reset before the bridge closes the driver connection."""
        await self._worker.clear()

    async def _follow(self, on_event: OnEvent, authorize: Authorize) -> str:
        while True:
            match await self._queue.get():
                case _Finish(summary):
                    return summary
                case _Step() as step:
                    self._current = step
                    answer = await self._carry_out(step, on_event, authorize)
                    self._current = None
                    self.driving.answer(answer)

    async def _carry_out(self, step: _Step, on_event: OnEvent, authorize: Authorize) -> StepAnswer:
        # A queued click may target the old screen. Only a fresh step can send input
        # after an interruption. Observations still wait for the usual admission.
        if self._review:
            return StepAnswer(step.id, "not_run", note=self._review)
        if step.holds != getattr(authorize, "holds", 0) and may_drive_input(step.code):
            return StepAnswer(step.id, "not_run", note="Not run: interrupted while queued. Observe again before acting.")
        target = observation_target(step.code)
        full = target is not None and self._inputs.needs_observation
        checked_code = full_observation(step.code) if full else step.code
        note = check(checked_code, known=KNOWN)
        if note is not None:
            return StepAnswer(step.id, "not_run", note=note)
        if self._review_app is not None and (target != self._review_app or step.holds != getattr(authorize, "holds", 0)):
            return StepAnswer(step.id, "not_run", note=LOOK)
        note = self._inputs.refusal(step.code)
        if full:
            step = replace(step, code=checked_code)
        if note is not None:
            # Only a separate, explicit confirmation can substitute for a read on a known repeat.
            # Pin the question even if the user toggles Confirm All during the focus wait.
            asks = getattr(authorize, "asks", None)
            if (self._inputs.refusal(step.code, individual=True) is None and asks is not None
                    and asks(step.title, step.code)):
                note = await authorize(step.title, step.code, always_ask=True, risky=step.risky)
        elif step.risky:
            note = await authorize(step.title, step.code, risky=True)
        else:
            note = await authorize(step.title, step.code)
        if note is not None:
            return StepAnswer(step.id, "not_run", note=note)

        async def send():
            self._inputs.dispatched(step.code)
            on_event("tool_call", {"name": TOOL, "arguments": {"code": step.code, "title": step.title}})
            return await self.driving.desktop.call(step.title, step.code)

        try:
            # Cut at code_loop's limit, or when the run is paused or stopped; the desktop's worker is then reset.
            final_check = getattr(authorize, "before_dispatch", None)

            def check_step(*, cancelled: bool = False) -> str | None:
                interrupted = step.holds != getattr(authorize, "holds", 0) and may_drive_input(step.code)
                if final_check is not None:
                    return final_check(cancelled=cancelled or interrupted)
                return "Interrupted. Observe again before acting." if interrupted else None

            result = await limited(send, step.code, getattr(authorize, "held", None),
                                   worker=self._worker, before_dispatch=check_step)
        except asyncio.CancelledError:
            on_event("tool_cancelled", {"name": TOOL, "effect": "possible"})
            raise
        except Exception as error:
            # Answered here: the failure event cancels this task, which may land in the turn's cleanup.
            self._current = None
            self.driving.answer(StepAnswer(step.id, "failed", note=FAILED))
            on_event("tool_error", {"name": TOOL, "error": str(error) or type(error).__name__})
            raise
        if isinstance(result, Cut):
            if not result.started:
                return StepAnswer(step.id, "not_run", note=result.note)
            if may_drive_input(step.code):
                self._inputs.uncertain()
            on_event("tool_cancelled", {"name": TOOL, "effect": "possible"})
            return StepAnswer(step.id, "ran", ({"type": "text", "text": result.note},), is_error=True)
        on_event("tool_result", {"name": TOOL, "result": dict(result)})
        answer = _ran(step.id, result)
        notice = inspect_notice(answer.content)
        if notice is not None:
            answer = replace(answer, note=self._handoff(notice, target))
        elif target is not None and _visible(answer, full=full) and step.holds == getattr(authorize, "holds", 0):
            self._inputs.observed(target)
            self._review_app = None
        elif full:
            answer = replace(answer, note="No complete observation. Check the app with the user before continuing.")
        elif answer.is_error and may_drive_input(step.code):
            self._inputs.uncertain()
        note = self._worker.cleared_note()
        if note is not None:
            answer = replace(answer, content=({"type": "text", "text": note}, *answer.content))
        return answer

    def _answer_rest(self, outcome: Outcome, note: str) -> None:
        """Every step not yet answered, the one under way first, gets this outcome."""
        waiting = [self._current] if self._current is not None else []
        self._current = None
        while not self._queue.empty():
            item = self._queue.get_nowait()
            if isinstance(item, _Step):
                waiting.append(item)
        for step in waiting:
            self.driving.answer(StepAnswer(step.id, outcome, note=note))
