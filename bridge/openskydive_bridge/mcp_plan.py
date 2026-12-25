"""One caller-authored plan. Each read and input uses the owning Drive connection."""

from collections.abc import Callable
import asyncio
import re

from .authorizer import NOT_RUN
from .mcp_forms import Ask
from .plan_runner import PlanRun, Reply
from .plan_steps import MAX_STEPS
from .remote_control import RemoteControl
from .remote_state import TaskView, WORKING

_FIELDS = {
    "click": set(), "double_click": set(), "key": {"text"}, "type": {"text"},
    "scroll": {"direction", "pages"}, "wait": {"seconds"},
}
_FULL = re.compile(r"^Tree: full\b", re.MULTILINE)
_PARTIAL = re.compile(r"^\s*Tree: (?:diff|unchanged|unavailable)\b", re.MULTILINE | re.IGNORECASE)
_REVIEW = "Check task_status and observe before replanning. An input may already have run. Never retry blindly."


def _problem(app: str, steps: list[dict]) -> str | None:
    if not app.strip() or app.strip().isdigit() or len(app) > 180 or not app.isprintable():
        return "Choose one open app by name."
    if not 1 <= len(steps) <= MAX_STEPS:
        return f"Use 1 to {MAX_STEPS} steps."
    for i, item in enumerate(steps, 1):
        kind = item["kind"]
        fields = {"kind", "title", "risky", "expect"} | _FIELDS[kind]
        if kind != "wait":
            fields.update(("element", "label"))
            if "element" not in item or not item.get("label", "").strip():
                return f"Step {i} needs a current element number and label."
        if not item["title"].strip() or set(item) - fields:
            return f"Check the title and fields for step {i}."
        expect = item["expect"]
        if (expect["kind"] == "tree_text") != ("text" in expect):
            return f"Step {i} needs text only with tree_text."
    return None


class _Drive:
    def __init__(self, remote: RemoteControl, view: TaskView, ask: Ask | None):
        self.remote = remote
        self.view = view
        self.ask = ask
        self.epoch = view.interruptions
        self.reason = ""

    def interrupted(self) -> bool:
        return (not self.remote.connected or self.remote.state.current is not self.view
                or self.epoch != self.view.interruptions or self.view.phase != WORKING)

    async def sleep(self, seconds: float) -> None:
        # Even a ten-second wait must yield promptly on stop or disconnect.
        while seconds > 0 and not self.interrupted():
            await asyncio.sleep(min(seconds, 0.1))
            seconds -= 0.1

    async def act(self, title: str, code: str, *, risky: bool = False) -> Reply | str:
        return await self._send(title, code, risky)

    async def read(self, code: str) -> Reply | str:
        return await self._send("Check the app window", code, False, reading=True)

    async def _send(self, title: str, code: str, risky: bool, *, reading: bool = False) -> Reply | str:
        if self.reason or self.interrupted():
            self.reason = self.reason or "interrupted"
            return _REVIEW
        result = await self.remote.act(title, code, ask=self.ask, plan_risk=risky)
        status = result.status
        outcome = status["outcome"]
        note = status.get("note")
        if self.interrupted() or status.get("task") != self.view.id:
            self.reason = "interrupted"
            return _REVIEW
        listing = reading and code.startswith("print(computer.list_windows(")
        if listing and outcome == "not_run" and (note or "").startswith("Not run: Private mode shares only "):
            # No system-wide catalogue is available. Continue only through the shared app's own tree.
            return Reply(False, "")
        if outcome != "ran" or note:
            if not reading and outcome == "not_run" and note in (NOT_RUN["dry"], NOT_RUN["guide"]):
                return note
            self.reason = outcome if outcome != "ran" else "review"
            return _REVIEW
        if not reading:
            return Reply(not status.get("is_error"), "")
        text = "\n".join(b["text"] for b in result.content
                         if b.get("type") == "text" and isinstance(b.get("text"), str))
        if listing:
            # Listing is advisory and unavailable on some platforms. The scoped tree is mandatory.
            return Reply(not status.get("is_error"), text)
        if (status.get("is_error") or not _FULL.search(text) or _PARTIAL.search(text)
                or len(text) > 512_000):
            self.reason = "incomplete_observation"
            return _REVIEW
        return Reply(True, text)


async def execute(remote: RemoteControl, view: TaskView, app: str, steps: list[dict],
                  ask: Ask | None, local_checks: Callable[[], bool]) -> dict:
    result = {"task": view.id, "complete": False, "verified": 0, "total": len(steps), "outcome": "not_run"}
    if problem := _problem(app, steps):
        return {**result, "note": problem}

    def advise(before: str, after: str) -> str | None:
        if not local_checks():
            return None
        from .decision_model import classify

        return classify(before, after)

    drive = _Drive(remote, view, ask)
    runner = PlanRun(drive, checked_batch=True, advise=advise, budget=540, sleep=drive.sleep)
    plan = await runner({"app": app.strip(), "steps": steps})
    # Never copy the desktop tree, typed content, or a raw error into an MCP batch result.
    records = [{k: v for k, v in record.items() if k in ("kind", "result", "local_status")}
               for record in plan.records]
    verified = sum(record.get("result") == "ok" for record in records)
    complete = plan.complete and verified == len(steps) and not drive.interrupted()
    result.update(phase=view.phase, steps=records, verified=verified, complete=complete)
    if complete:
        return {**result, "outcome": "verified"}
    if records and all(record.get("result") == "shown" for record in records):
        return {**result, "outcome": "shown", "note": "Shown only. Nothing ran."}
    reason = drive.reason or plan.refused or plan.cut or "check_not_met"
    outcome = "stopped_by_user" if view.phase == "stopped" else "incomplete" if records else "not_run"
    return {**result, "outcome": outcome, "reason": reason, "note": _REVIEW}
