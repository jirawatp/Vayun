"""One caller-authored plan. Each read and input uses the owning Drive connection."""

import asyncio
import re

from .authorizer import NOT_RUN
from .decision_model import BUILTIN, DecisionChoice, Selection, classify, external_labels
from .mcp_forms import Ask
from .plan_runner import PlanRun, Reply, StatusHint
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
        self.observation = ""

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
        self.observation = result.step_id
        return Reply(True, text)


class _Checks:
    """One optional model request per plan step. Never carry a status across steps or tasks."""

    def __init__(self, drive: _Drive, choice: Selection, steps: list[dict]):
        self.drive = drive
        self.choice = choice
        self.typed = [" ".join(s["text"].lower().split()) for s in steps if s["kind"] == "type" and s.get("text")]
        self.asked = 0
        self.selected: DecisionChoice | None = None
        self.labels: list[str] = []
        self.loading = False

    async def __call__(self, number: int, before: str, after: str, remaining: float) -> StatusHint | None:
        selected = self.choice()
        if selected is None:
            return None
        if selected == BUILTIN:
            return StatusHint(classify(before, after))
        labels = external_labels(before, after, self.typed)
        if number == self.asked:
            if selected != self.selected:
                self.drive.reason = "decision_changed"
                return StatusHint("unavailable", external=True)
            if self.labels == labels:
                return StatusHint("loading", external=True) if self.loading else None
            # The status changed while waiting. Check new failures locally, without another API call.
            state = classify(before, after)
            if state != "blocked" and self.loading:
                # A changing percentage is still the same operation, even in unfamiliar wording.
                previous = {re.sub(r" [0-9]+%$", "", s).lower() for s in self.labels}
                if any(re.sub(r" [0-9]+%$", "", s).lower() in previous for s in labels):
                    return StatusHint("loading", external=True)
            return StatusHint(state)
        if not labels:
            return None
        drive = self.drive
        if drive.interrupted():
            drive.reason = "interrupted"
            return StatusHint("unavailable", external=True)
        self.asked, self.labels, self.selected = number, labels, selected
        state = await drive.remote.decision_check(drive.view, drive.observation, labels, remaining)
        if drive.interrupted() or selected != self.choice():
            drive.reason = "interrupted" if drive.interrupted() else "decision_changed"
            return StatusHint("unavailable", external=True)
        if state == "unavailable":
            drive.reason = "decision_unavailable"
        self.loading = state == "loading"
        return StatusHint(state, external=True)


async def execute(remote: RemoteControl, view: TaskView, app: str, steps: list[dict],
                  ask: Ask | None, choice: Selection) -> dict:
    result = {"task": view.id, "complete": False, "verified": 0, "total": len(steps), "outcome": "not_run"}
    if problem := _problem(app, steps):
        return {**result, "note": problem}

    drive = _Drive(remote, view, ask)
    runner = PlanRun(drive, checked_batch=True, advise=_Checks(drive, choice, steps), budget=540, sleep=drive.sleep)
    plan = await runner({"app": app.strip(), "steps": steps})
    # Never copy the desktop tree, typed content, or a raw error into an MCP batch result.
    records = [{k: v for k, v in record.items() if k in ("kind", "result", "local_status", "decision_status")}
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
    note = "Check decision model settings in Vayun. " if reason.startswith("decision_") else ""
    return {**result, "outcome": outcome, "reason": reason, "note": note + _REVIEW}
