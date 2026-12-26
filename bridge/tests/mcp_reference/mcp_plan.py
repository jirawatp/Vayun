"""One caller-authored plan. Each read and input uses the owning Drive connection."""

import asyncio
import hashlib
import re

from openskydive_bridge.authorizer import NOT_RUN
from openskydive_bridge.decision_model import BUILTIN, DecisionChoice, Selection, classify, external_labels
from openskydive_bridge.plan_runner import PlanRun, Reply, StatusHint
from openskydive_bridge.plan_steps import MAX_STEPS, app_name, window_state
from openskydive_bridge.window_frames import app_of, frame_from_result, image_code, unusable, window_of

from .mcp_forms import Ask
from .remote_control import RemoteControl, StepResult
from .remote_state import TaskView, WORKING

_FIELDS = {
    "click": set(), "double_click": set(), "key": {"text"}, "type": {"text"},
    "scroll": {"direction", "pages"}, "wait": {"seconds"},
}
_FULL = re.compile(r"^Tree: full\b", re.MULTILINE)
_PARTIAL = re.compile(r"^\s*Tree: (?:diff|unchanged|unavailable)\b", re.MULTILINE | re.IGNORECASE)
_REVIEW = "Check task_status and observe before replanning. An input may already have run. Never retry blindly."
_WINDOW_SIZE = re.compile(r"^Image: window ([0-9]{1,4})x([0-9]{1,4}) px\b", re.M)


def _actions(steps: list[dict]):
    for item in steps:
        if item["kind"] == "choose":
            yield from (option["action"] for option in item["options"])
        else:
            yield item


def _normalized(text: str) -> str:
    return " ".join(text.casefold().split())


def _safe_choices(remote: RemoteControl, steps: list[dict]) -> bool:
    """Conditions and goals leave the app. Reject secrets and echoes of input from any branch."""
    inputs = {(_normalized(item["text"]), item["kind"]) for item in _actions(steps) if item.get("text")}
    for item in steps:
        if item["kind"] != "choose":
            continue
        conditions = [o["when"] for o in item["options"]]
        if len({_normalized(text) for text in conditions}) != len(conditions):
            return False
        for text in [item["goal"], *conditions]:
            normalized = _normalized(text)
            if not remote.safe_description(text) or any(value and re.search(
                    re.escape(value) if kind == "type" and len(value) >= 3 else r"(?<!\w)" + re.escape(value) + r"(?!\w)", normalized)
                    for value, kind in inputs):
                return False
    return True


def _picture(result: StepResult, app: str, target: str) -> tuple[tuple[int, str], bytes] | None:
    """Keep a fingerprint only. Captions include delivery IDs, so compare the actual pixels' PNG and window."""
    images = [b for b in result.content if b.get("type") == "image"]
    if len(images) != 1 or images[0].get("mimeType") != "image/png":
        return None
    encoded = images[0].get("data")
    if not isinstance(encoded, str) or not 1 <= len(encoded) <= 6 * 1024 * 1024:
        return None
    frame = frame_from_result(result, 0)
    if isinstance(frame, str) or unusable(frame) or frame.on_screen is not True:
        return None
    if (not frame.data.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
            or not frame.data.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82")
            or not 0 < frame.width <= 8192 or not 0 < frame.height <= 8192
            or frame.width * frame.height > 16 * 1024 * 1024):
        return None
    # The driver can describe one capture in two blocks: the observation's "Image: Window 0"
    # and the PNG's "Image: window 300x200 px" caption. Both must name this window only.
    if (_WINDOW_SIZE.findall(frame.caption) != [(str(frame.width), str(frame.height))]
            or len(re.findall(r"^Image: (?!Window [0-9]+$)", frame.caption, re.M)) != 1
            or any(ref != target for ref in re.findall(r"^(?:Image: Window |Window references?: )(.+)$",
                                                        frame.caption, re.M))
            or any(ref != target for ref in re.findall(r"^Image note \(Window (\d+)\):", frame.caption, re.M))
            or len(re.findall(r"^Window \d+", frame.caption, re.M)) != 1
            or (app_of(frame.caption) or "").casefold() != app.casefold()):
        return None
    window = window_of(frame.caption)
    if window is None or str(window[0]) != target:
        return None
    return window, hashlib.sha256(frame.data).digest()


def _problem(app: str, steps: list[dict]) -> str | None:
    if not app.strip() or app.strip().isdigit() or len(app) > 180 or not app.isprintable():
        return "Choose one open app by name."
    if not 1 <= len(steps) <= MAX_STEPS:
        return f"Use 1 to {MAX_STEPS} steps."
    if sum(item["kind"] == "choose" for item in steps) > 4:
        return "Use at most four visual choices per plan."
    for i, item in enumerate(steps, 1):
        kind = item["kind"]
        if kind == "choose":
            actions = [option["action"] for option in item["options"]]
            if any(action["expect"]["kind"] != "tree_text" for action in actions):
                return f"Step {i} needs an exact tree_text check in every option."
            if issue := _problem(app, actions):
                return f"Check the alternatives for step {i}. {issue}"
            continue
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
    def __init__(self, remote: RemoteControl, view: TaskView, ask: Ask | None, app: str,
                 selection: Selection, visual: DecisionChoice | None):
        self.remote = remote
        self.view = view
        self.ask = ask
        self.epoch = view.interruptions
        self.reason = ""
        self.observation = ""
        self.app = app
        self.selection = selection
        self.visual = visual

    def interrupted(self) -> bool:
        return (not self.remote.connected or self.remote.state.current is not self.view
                or self.epoch != self.view.interruptions or self.view.phase != WORKING)

    def _active(self) -> bool:
        if self.interrupted():
            self.reason = self.reason or "interrupted"
        elif self.visual is not None and self.visual != self.selection():
            self.reason = self.reason or "decision_changed"
        return not self.reason

    async def _capture(self, target: str):
        if not self._active():
            return None
        result = await self.remote.act("Check the app window for a visual choice", image_code(self.app),
                                       ask=self.ask, plan_risk=False)
        status = result.status
        if (not self._active() or status.get("task") != self.view.id or status.get("outcome") != "ran"
                or status.get("is_error") or status.get("note")):
            return None
        self.observation = result.step_id
        return _picture(result, self.app, target)

    async def choose(self, item: dict, tree: str) -> int:
        target = window_state(tree).target
        if target is None or (app_name(tree) or "").casefold() != self.app.casefold():
            self.reason = "vision_window_unavailable"
            return -1
        before = await self._capture(target)
        if before is None or not self._active():
            self.reason = self.reason or "vision_window_unavailable"
            return -1
        choice = await self.remote.vision_check(self.view, self.observation, item["goal"], item["options"])
        if not self._active():
            return -1
        if choice <= 0:
            self.reason = "vision_abstained" if choice == 0 else "vision_unavailable"
            return -1
        if await self._capture(target) != before:
            self.reason = self.reason or "vision_window_changed"
            return -1
        return choice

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
        if not self._active():
            return _REVIEW
        result = await self.remote.act(title, code, ask=self.ask, plan_risk=risky)
        status = result.status
        outcome = status["outcome"]
        note = status.get("note")
        if not self._active() or status.get("task") != self.view.id:
            self.reason = self.reason or "interrupted"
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
        self.typed = [_normalized(s["text"]) for s in _actions(steps) if s["kind"] == "type" and s.get("text")]
        self.visual = {i for i, item in enumerate(steps, 1) if item["kind"] == "choose"}
        self.asked = 0
        self.selected: DecisionChoice | None = None
        self.labels: list[str] = []
        self.loading = False

    async def __call__(self, number: int, before: str, after: str, remaining: float) -> StatusHint | None:
        selected = self.choice()
        if selected is None:
            return None
        if selected == BUILTIN or number in self.visual:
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

    visual = None
    if any(item["kind"] == "choose" for item in steps):
        visual = choice()
        if visual is None or not visual.vision or visual.provider == BUILTIN.provider or not remote.can_choose(view):
            return {**result, "reason": "vision_disabled",
                    "note": "Visual choices require Act mode and an enabled vision model outside Private mode."}
        if not _safe_choices(remote, steps):
            return {**result, "reason": "vision_description",
                    "note": "Use distinct short visual conditions. Leave out typed values and sensitive details."}
    drive = _Drive(remote, view, ask, app.strip(), choice, visual)
    runner = PlanRun(drive, checked_batch=True, advise=_Checks(drive, choice, steps),
                     choose=drive.choose if visual else None, budget=540, sleep=drive.sleep)
    plan = await runner({"app": app.strip(), "steps": steps})
    # Never copy the desktop tree, typed content, or a raw error into an MCP batch result.
    records = [{k: v for k, v in record.items() if k in ("kind", "result", "local_status", "decision_status", "choice")}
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
