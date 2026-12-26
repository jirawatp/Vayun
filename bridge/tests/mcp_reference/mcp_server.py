"""An MCP server that lets another agent use the user's desktop through the running Vayun app.

The calling agent drives a task itself (begin, observe, act or run_plan, finish) or hands one over (run_task).
Either way the app shows each step in its overlay, asks the user before risky ones, and stops on Esc Esc.
This file is wiring; the behaviour is in remote_control, remote_state and app_link.
"""

import argparse
import json
import os
import re
import sys
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Callable, Literal, Mapping

from mcp.server.fastmcp import FastMCP
from mcp.types import ImageContent, TextContent
from pydantic import BaseModel, ConfigDict, Field

from openskydive_bridge.app_paths import APP_ID
from openskydive_bridge.decision_model import BUILTIN, DecisionChoice, Selection

from .app_link import AppLink, mcp_file, read_endpoint
from .mcp_forms import Ask
from .remote_control import BadRequest, RemoteControl, StepResult

DRIVE, HANDOFF = "drive", "handoff"
EVERY_TOOL_SET = frozenset((DRIVE, HANDOFF))
MAX_REQUEST_IDS = 4096
REQUEST_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
DECISION_MODEL_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9_./:+@-]{0,127}")

INSTRUCTIONS = (
    "Vayun is a desktop app that operates the user's desktop apps visibly, on the user's own screen, "
    "and shows each step in an overlay. There are two ways to use it. Drive: call begin, then observe and act "
    "with your own judgment. Use run_plan for a short sequence of known, labelled targets in one app "
    "with a check after each step. When the user enables visual choices, you can let their model pick among "
    "options you supply for a choose step. You still plan and decide when to finish. Hand off: run_task gives Vayun's own agent "
    "a task in plain words and returns its result. "
    "Before a step that looks risky (sending, deleting, paying and the like) it asks the user in Vayun "
    "or their chosen MCP client. Wait for their decision. Never answer a form for them. "
    "Spotting such steps is best effort. The user can make it ask before every step. "
    "The user can stop any task with Esc Esc and can enable pause on mouse or keyboard input."
)

SDK_FALLBACK = (
    "Write synchronous Python using the preloaded `computer` object of the openJiuwen computer-use SDK. "
    "`computer.list_apps()` lists apps; `app = computer.app('Mail')` then `app.read()` returns its "
    "accessibility tree and a screenshot; elements are clicked by number, e.g. `app.element(7).click()`, "
    "and text is typed with `type_text`. The session persists across calls."
)


def _sdk_guide() -> str:
    """The SDK's own usage guide when computer-use is installed beside this server, else a short one."""
    try:
        from computer_use_mcp.instructions import DESCRIPTION
    except ModuleNotFoundError:
        return SDK_FALLBACK
    return DESCRIPTION


ACT = """Carry out one step on the user's desktop through Vayun, as computer-use Python code.

Call begin first. title is a short imperative phrase in the user's language that says what the
step does ("Click Send", "Type the subject"); the user sees it in Vayun's overlay. If the step
sends, deletes, pays, buys, submits, posts, publishes or transfers something, or types a password,
start the title with that word: Vayun reads titles and code to decide when it asks the user
first, and such a step waits until the user picks Allow or Skip.

The first content block is JSON: outcome is "ran", "not_run" (with a note: the user chose Skip, or
the task is a dry run or a guide, so the step was shown and not done), "stopped_by_user" (Esc Esc;
end your work), "failed", "no_task" or "no_answer". After it come the text and screenshots the code
produced. A paused step may wait for the user to resume.

Use a unique request_id for each intended step. This optional label is 1–64 ASCII letters, digits,
dots, underscores or hyphens, starting with a letter or digit. Never put personal data in it.
Reuse the same ID on a retry within this task. Vayun refuses a duplicate with "not_run" even
when the original call timed out. Check task_status and observe before deciding what to do next.

Check the target before moving the pointer or clicking and the focused field before typing.
After each move, click or edit, observe and verify the result before more input. Never repeat an
uncertain action blindly. At a CAPTCHA, pause for the user. On HTTP 429, respect the service's
wait instructions. Use an official API only when authorized. Stay in the UI for UI-only tasks.

In guide mode nothing is clicked: name the spot to click as computer.point((x, y)) in pixels of
your latest screenshot and Vayun circles it for the user.

"""


def tool_sets(text: str) -> frozenset[str]:
    """The tool sets named in a --tools value such as "drive,handoff"."""
    names = frozenset(name.strip() for name in text.split(",") if name.strip())
    unknown = names - EVERY_TOOL_SET
    if unknown or not names:
        raise ValueError(f"Unknown tool set {', '.join(sorted(unknown)) or text!r}. Use drive, handoff or both.")
    return names


def _block(block: Mapping[str, Any]) -> TextContent | ImageContent | None:
    if block.get("type") == "text" and isinstance(block.get("text"), str):
        return TextContent(type="text", text=block["text"])
    if block.get("type") == "image" and isinstance(block.get("data"), str) and isinstance(block.get("mimeType"), str):
        return ImageContent(type="image", data=block["data"], mimeType=block["mimeType"])
    return None


def _content(result: StepResult) -> list[TextContent | ImageContent]:
    status = TextContent(type="text", text=json.dumps(result.status, ensure_ascii=False))
    return [status, *(shown for block in result.content if (shown := _block(block)) is not None)]


def _ask_user(server: FastMCP) -> Ask | None:
    """Capture only this tool's client and request id. Form support says nothing about the app's preference."""
    try:
        request = server.get_context().request_context
        session, request_id = request.session, request.request_id
        capability = session.client_params.capabilities.elicitation
        if capability is None:
            return None
        # Before URL mode, clients advertised form support with {}. URL-only clients cannot ask here.
        modes = capability if isinstance(capability, dict) else capability.model_dump(exclude_none=True)
        if modes and not isinstance(modes.get("form"), dict):
            return None
        elicit = getattr(session, "elicit_form", None) or session.elicit
    except (AttributeError, LookupError, ValueError):
        return None  # Direct tool call or older SDK without elicitation.

    async def ask(question: str) -> bool:
        thai = re.search(r"[\u0e00-\u0e7f]", question) is not None
        heading = "Vayun ขออนุญาตทำขั้นตอนนี้" if thai else "Vayun needs your permission for this step."
        title = "อนุญาตเฉพาะขั้นตอนนี้" if thai else "Allow this step"
        response = await elicit(
            f"{heading}\n\n{question}",
            {"type": "object", "properties": {"allow": {"type": "boolean", "title": title}}, "required": ["allow"]},
            related_request_id=request_id,
        )
        content = getattr(response, "content", None)
        return (response.action == "accept" and isinstance(content, dict)
                and content.keys() == {"allow"} and content["allow"] is True)

    return ask


class PlanCheck(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    kind: Literal["tree_text", "screen_change"]
    text: str | None = Field(default=None, max_length=500, description="tree_text: exact text that will appear.")


class PlanStep(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True, allow_inf_nan=False)
    kind: Literal["click", "double_click", "type", "key", "scroll", "wait"]
    title: str = Field(min_length=1, max_length=180, description="One short action in the user's language.")
    element: int | None = Field(default=None, ge=0, description="Element number in the current app tree, except for wait.")
    label: str | None = Field(default=None, max_length=500, description="Label beside the element number.")
    text: str | None = Field(default=None, max_length=200, description="One line to type, or a key chord.")
    direction: Literal["up", "down", "left", "right"] | None = None
    pages: float | None = Field(default=None, gt=0, le=10)
    seconds: float | None = Field(default=None, gt=0, le=10)
    risky: bool = Field(default=False, description="Mark any irreversible or sensitive action.")
    expect: PlanCheck


class VisualOption(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    when: str = Field(min_length=1, max_length=180, description="Visible condition. Shared with the vision model.")
    action: PlanStep = Field(description="Preplanned action with an exact tree_text check. Never sent as code.")


class VisualChoice(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    kind: Literal["choose"]
    goal: str = Field(min_length=1, max_length=240, description="Short visual goal. Shared with the vision model.")
    options: list[VisualOption] = Field(min_length=2, max_length=6)


def _add_drive_tools(server: FastMCP, remote: RemoteControl, choice: Selection) -> None:
    # The caller's labels belong to this server's drive task only. Never send them to the desktop
    # or cache the original result, which may include a screenshot.
    task_id: str | None = None
    seen: set[str] = set()
    # A plan's internal reads advance the driver's diff base without showing it to the caller.
    needs_full: set[str] = set()
    planning = False
    active = 0
    busy = "A Drive call is pending. Check task_status or stop. Do not queue input."

    @contextmanager
    def ordinary_call():
        nonlocal active
        if planning:
            raise BadRequest(busy)
        active += 1
        try:
            yield
        finally:
            active -= 1

    def reserve(request_id: str) -> str | None:
        if not REQUEST_ID.fullmatch(request_id):
            return "Invalid request_id. Use 1–64 ASCII letters or digits, with . _ - allowed after the first."
        if request_id in seen:
            return "Duplicate request_id. The earlier step may have run. Check task_status and observe."
        if len(seen) >= MAX_REQUEST_IDS:
            return "Task request_id limit reached. Check task_status and observe before finishing."
        # Shared by act and run_plan. A timeout or cancellation does not free a reservation.
        seen.add(request_id)
        return None

    def refused(note: str) -> list[TextContent | ImageContent]:
        status = {"outcome": "not_run", "note": note}
        if task_id is not None and (view := remote.state.task(task_id)) is not None:
            status.update(task=view.id, phase=view.phase)
        return _content(StepResult(status))

    @server.tool()
    async def begin(goal: str, mode: str = "act") -> dict[str, Any]:
        """Start a task in Vayun that you carry out yourself, step by step, with act.

        goal is what the task is for, in plain words; the user sees it in Vayun's overlay.
        mode: "act" does the steps; "dry" shows each step as a plan and clicks nothing; "guide"
        shows the user where to click so they do it themselves. Refused while another task runs,
        whoever started it. End with finish.
        """
        nonlocal task_id
        with ordinary_call():
            started = await remote.begin(goal, mode)
        task_id = started["task"]
        seen.clear()  # A rejected begin leaves the previous task's reservations intact.
        needs_full.clear()
        return started

    @server.tool()
    async def observe(app: str = "") -> list[TextContent | ImageContent]:
        """Look at the screen through Vayun: the accessibility tree and a screenshot.

        With app (an app name such as "Mail"), looks at that app's window; without, at the whole desktop.
        Same result as act, and it never clicks or types.
        """
        title = f"Looking at {app}" if app else "Looking at the screen"
        target = app.strip().casefold()
        full = "full=True" if target in needs_full else ""
        code = f"computer.app({app!r}).read({full})" if app else "computer.read()"
        with ordinary_call():
            result = await remote.act(title, code, ask=_ask_user(server))
            if result.status["outcome"] == "ran" and not result.status.get("is_error") and result.content:
                needs_full.discard(target)
            return _content(result)

    @server.tool(description=ACT + _sdk_guide())
    async def act(title: str, code: str, request_id: str = None) -> list[TextContent | ImageContent]:
        # Keep the field a string. FastMCP pre-parses the ID "null" as None for a str | None field.
        if planning:
            return refused(busy)
        if request_id is not None and (note := reserve(request_id)):
            return refused(note)
        with ordinary_call():
            return _content(await remote.act(title, code, ask=_ask_user(server)))

    @server.tool()
    async def run_plan(app: str, steps: list[PlanStep | VisualChoice], request_id: str) -> dict[str, Any]:
        """Run 1–12 checked steps in Vayun after begin and observe. You plan and judge the result.

        Use one open app by name. Every input needs its current element number and label.
        Use type with text, key with a chord, scroll with direction, or wait with seconds only.
        For every step require expect={"kind":"tree_text","text":"text Saved"} for a new
        occurrence or {"kind":"screen_change"} for a changed tree. Prefer exact text.
        Mark sends, submissions, purchases, deletes, passwords and similar steps risky.
        In Act mode, with visual choices enabled, up to 4 steps may instead be
        {"kind":"choose","goal":"...","options":[{"when":"visible condition","action":{...}},...]}.
        Give 2–6 alternatives, each a normal step with an exact tree_text check. The selected model
        receives one app-window screenshot, goal, conditions and action kinds. Omit private details.
        It may pick one option or abstain. A missing target, changed picture or uncertain result stops the plan.
        Each step keeps its own permission check. Never supply a person's answer.
        Use one unique opaque request_id per plan (1–64 ASCII letters, digits, . _ -).
        Reuse that ID on a retry. On interruption, refusal or failed check, stop and observe
        before replanning. Never blindly repeat a step. Finish the task separately.
        """
        nonlocal planning
        refused_plan = {"complete": False, "verified": 0, "outcome": "not_run"}
        if active or planning:
            return {**refused_plan, "note": busy}
        if task_id is None or (view := remote.state.task(task_id)) is None or view.finished:
            return {**refused_plan, "note": "Call begin first."}
        if note := reserve(request_id):
            return {**refused_plan, "note": note}
        planning = True
        try:
            from .mcp_plan import execute

            if app.strip() and len(app) <= 180:
                needs_full.add(app.strip().casefold())
            return await execute(remote, view, app, [item.model_dump(exclude_none=True) for item in steps],
                                 _ask_user(server), choice)
        finally:
            planning = False

    @server.tool()
    async def finish(summary: str) -> dict[str, Any]:
        """End the task you began in Vayun, with a one-line summary the user sees, and return its outcome."""
        with ordinary_call():
            return await remote.finish(summary)


def _add_handoff_tools(server: FastMCP, remote: RemoteControl) -> None:
    @server.tool()
    async def run_task(text: str, mode: str = "act", wait: bool = True) -> dict[str, Any]:
        """Ask Vayun to carry out a task in the user's desktop apps.

        Vayun operates the user's desktop apps visibly: it clicks and types on
        the user's real screen and shows each step in its overlay. Say what you want
        done in plain words, as you would to a person, e.g. "Export the open report
        as a PDF to the Desktop".

        mode: "act" does the task; "dry" plans it without clicking or typing and
        returns the steps it would take; "guide" shows the user each step to do
        themselves.

        Confirmations for steps that look risky (sending, deleting, paying,
        entering a password) are answered by the user in the overlay or their chosen MCP client,
        so a run may wait on them. Spotting such steps is best effort. Only one task runs at a time.

        wait=True returns when the task is done, failed or stopped, with its
        outcome, summary and the titles of the steps taken; after 10 minutes it
        returns the status so far with outcome "still_running". wait=False returns
        the task id at once; follow it with task_status.
        """
        return await remote.run_task(text, mode, wait, ask=_ask_user(server) if wait else None)

    @server.tool()
    async def set_mode(mode: str) -> dict[str, Any]:
        """Set the mode Vayun uses for tasks the user starts next: "act", "dry" or "guide".

        "act" operates the user's apps, "dry" only plans, "guide" shows the user
        what to do. run_task and begin take their own mode and do not need this.
        """
        return await remote.set_mode(mode)


def build_server(remote: RemoteControl, tool_set: frozenset[str], *,
                 local_checks: Callable[[], bool] = lambda: False,
                 decision_provider: Selection | None = None) -> FastMCP:
    # FastMCP's default formats a console log line for every request on the stdio path.
    server = FastMCP("vayun", instructions=INSTRUCTIONS, log_level="WARNING")
    if DRIVE in tool_set:
        _add_drive_tools(server, remote, decision_provider or (lambda: BUILTIN if local_checks() else None))
    if HANDOFF in tool_set:
        _add_handoff_tools(server, remote)

    @server.tool()
    async def task_status() -> dict[str, Any]:
        """Report the task Vayun is running, or the last one it ran.

        Gives the task id, its phase (working, waiting_for_user, paused, done,
        failed, stopped, lost, or idle when nothing has run), the titles of the
        steps so far, and the summary or failure. "waiting_for_user" means the user
        has a question to answer in Vayun or their MCP client. "waiting_for" says which. Of a task
        the user started in Vayun, only its id and phase are given.
        """
        return await remote.task_status()

    @server.tool()
    async def stop() -> dict[str, Any]:
        """Stop the task Vayun is running, whoever started it, and report its status.

        Steps already taken in the user's apps are not undone.
        """
        return await remote.stop()

    return server


def _arguments(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="vayun-mcp", description=__doc__.splitlines()[0])
    parser.add_argument("--tools", default="drive,handoff", help="Tool sets to offer: drive, handoff or both.")
    return parser.parse_args(argv)


def _settings_file(location: Path, env: Mapping[str, str], platform: str, home: Path) -> Path:
    if custom := env.get("VAYUN_HOME"):
        return Path(custom) / "settings.json"
    if platform not in ("win32", "darwin") and not env.get("VAYUN_MCP_FILE"):
        return Path(env.get("XDG_CONFIG_HOME") or home / ".config") / APP_ID / "settings.json"
    return location.with_name("settings.json")


def decision_provider(path: Path) -> DecisionChoice | None:
    """Only a saved user choice can enable inference. The MCP caller supplies no override."""
    try:
        with path.open("rb") as stream:
            preferences = json.loads(stream.read(256 * 1024))
    except (OSError, ValueError, RecursionError):
        return None
    if (not isinstance(preferences, dict) or preferences.get("mcpEnabled") is not True
            or preferences.get("localDecisionModel") is not True or preferences.get("privateMode") is not False):
        return None
    provider = preferences.get("decisionProvider", "builtin")
    if provider == "builtin":
        return BUILTIN
    if provider not in ("ollama", "lmstudio", "openai", "openai-decisions", "google", "deepseek", "openrouter", "custom"):
        return None
    model = preferences.get("decisionModel")
    address = preferences.get("decisionAddress", "")
    if not isinstance(model, str) or not model.strip() or not isinstance(address, str):
        return None
    # Mirror the app's model ID syntax. The provider decides which named models are available.
    if provider == "openai-decisions" and ("://" in model or not DECISION_MODEL_ID.fullmatch(model)):
        return None
    if (provider == "custom" and not address.strip()) or (provider != "custom" and address):
        return None
    return DecisionChoice(provider, model, address, vision=preferences.get("decisionVision") is True)


def local_checks_enabled(path: Path) -> bool:
    return decision_provider(path) == BUILTIN


def main() -> None:
    args = _arguments(sys.argv[1:])
    try:
        tool_set = tool_sets(args.tools)
    except ValueError as error:
        sys.exit(f"vayun-mcp: {error}")
    location = mcp_file(os.environ, sys.platform, Path.home())
    settings = _settings_file(location, os.environ, sys.platform, Path.home())
    build_server(RemoteControl(lambda: AppLink.open(read_endpoint(location))), tool_set,
                 decision_provider=lambda: decision_provider(settings)).run()


if __name__ == "__main__":
    main()
