"""The openJiuwen computer-use agent behind the AgentPort.

Nothing here can run without the computer-use library, so it is kept to
wiring: every decision lives in a module that is tested without it.
"""

import asyncio
import logging
import sys
import time
from typing import Any, Callable, Mapping

from .agent_port import Authorize, OnEvent
from .code_check import KNOWN, check
from .code_loop import Cut, Worker, limited, reset_when_held
from .driver_options import background_input
from .id_ledger import RENUMBERED_SAID, STALE_IDS, IdLedger, plan_app
from .model_config import (
    ANTHROPIC_CLIENT,
    DROP_OUTDATED_THINKING,
    THINKING_BINDING_BETA,
    ModelSettings,
    checks_thinking_history,
    reasoning_request,
    routing_request,
    from_env,
)
from . import driver_patches
from .openjiuwen_shapes import AgentFailed, Call, answer_text, as_sent, read_call
from .first_look import choose_app, exchange, look_code, running_apps
from . import open_first
from .restart import Refresher, with_apps
from .screenshot_budget import ScreenshotBudget

GATED_TOOL = "computer_use"
RESET_TOOL = "computer_use_reset"  # the driver's own tool: kills the worker running code
KEYLESS = "not-needed"
NOT_INSTALLED = "The computer-use agent is not installed"
# With no outputs of its own, openJiuwen's records reach only the root logger and the scrubbed stderr.
OPENJIUWEN_LOGS = {"output": [], "interface_output": [], "performance_output": []}
NO_RUN = "Not run: no task is running."
UNREADABLE = "Not run: the arguments were not one JSON object with a code string. Send the call again."
CHECK_FAILED = "Not run: Vayun could not check this step. Write it another way, or finish."

_LOG = logging.getLogger(__name__)


def _ignore(kind: str, data: dict[str, Any]) -> None:
    """No run is listening."""


async def _refuse(title: str, code: str, **options: Any) -> str | None:
    """No run is in charge, so nothing may be done, whatever the call asks with (the Authorizer's options)."""
    return NO_RUN


class RealAgent:
    """Builds the agent once, at ``warm`` or on first use, and keeps it for the life of the bridge."""

    # The texts of the id ledger (id_ledger.py), which every brain's calls go through here.
    STALE_IDS = STALE_IDS
    RENUMBERED_SAID = RENUMBERED_SAID

    def __init__(self, env: Mapping[str, str]):
        self._env = env
        self._screenshots = ScreenshotBudget()
        self._agent = None
        self._building: asyncio.Future | None = None  # the build under way in a worker thread, if any
        self._on_event: OnEvent = _ignore
        self._authorize: Authorize = _refuse
        self._refresher: Refresher | None = None
        self._runs = 0  # runs going on, waiting for the build included: a close put off to the build's end skips
        self._offers_watch = False  # whether the model has watch_and_click (code_loop's notes point to it)
        self._offers_plan = False  # whether the model has run_plan (the default agent's rail says so)
        self._offers_look = False  # whether a run starts with the bridge's first look (an agent with a rail to give it)
        self._look: tuple[dict, dict] | None = None
        self._hints = open_first.HINTS  # the ear's app to open for a spoken request (open_first.py)
        self._opened_only: str | None = None  # the app opened when that was the whole request: no model call
        # That open, as the model's call and reply, kept for the conversation's next run (a follow-up): the brain
        # then knows what was done in the turn it did not see.
        # Only what was done, not the window it read: its element numbers are not current by then. Not after
        # open_first.CARRY_S (review of 73797e7a).
        self._carried: tuple[str, float, tuple[dict, dict]] | None = None
        self._clock = time.monotonic
        self._worker = Worker()  # the driver's worker: reset on a pause or a stop between calls (code_loop.py)
        self._task_going = False  # a task of several runs (JiuwenAgent's follow-ups) clears the worker at its end
        # The driver session is the ledger's: counted up at each reset of the worker (a pause, a stop and a call cut at
        # its limit all reset it through ``Worker.reset``), after which the driver numbers the elements anew. A driver
        # connection replaced or restarted, or one that resets by itself after a cancelled call, counts too
        # (``_driver_renewed``).
        self.ledger = IdLedger()  # which element numbers the model may use, per driver session (id_ledger.py)
        self._toolkit = None
        self._driver: int | None = None  # the identity of the driver connection's session, as last seen
        self._self_reset = False  # whether the connection was last seen about to reset its worker by itself

    async def run(self, query: str, conversation_id: str, on_event: OnEvent, authorize: Authorize) -> str:
        self._runs += 1
        try:
            agent = await self._built()
            self._screenshots.begin(conversation_id)
            self._on_event, self._authorize = on_event, authorize
            if self._refresher is not None:
                self._refresher.started()
            # Code a call left running (a thread, another program) ends at a pause or a stop between calls too.
            watching = asyncio.ensure_future(reset_when_held(authorize, self._worker))
            self._look, self._opened_only = None, None
            try:
                if self._refresher is not None and self._gives_apps():
                    hint = self._hints.take(self._asked_for()) if open_first.enabled(self._env) else None
                    if not (self._offers_look and getattr(authorize, "acts_on_apps", False) is True):
                        hint = None  # opens only in a run that acts on apps (Act mode), as the session says
                    # Under the watch above: the listing waits in may_look while the run is paused.
                    listing = await (self._refresher.opening(closed=True) if hint else self._refresher.opening())
                    self.ledger.know_apps(running_apps(listing) if listing else [])
                    if self._offers_look:
                        self._look = await self._take_first_look(listing, hint)
                    query = with_apps(query, listing)
                carried, self._carried = self._carried, None
                if (self._look is None and carried is not None and carried[0] == conversation_id
                        and not self._started_early()
                        and self._clock() - carried[1] <= open_first.CARRY_S):
                    self._look = carried[2]
                if self._opened_only is not None:  # opening it was the whole request, and it opened
                    result = {"output": open_first.only_answer(self._opened_only, self._asked_for())}
                    self._carried = (conversation_id, self._clock(), open_first.carried(self._opened_only))
                    self._look = None
                else:
                    result = await agent.invoke({"query": query, "conversation_id": conversation_id})
                await self._verify_outcome()
            except asyncio.CancelledError:  # a stop, which may have come before the watch above saw it
                self._worker.clear_soon()
                raise
            except Exception:
                await self._task_ended()
                raise
            finally:
                watching.cancel()
                self._on_event, self._authorize = _ignore, _refuse
            await self._task_ended()
        finally:
            self._runs -= 1
        return answer_text(result) if self._task_going else self._worker.told(answer_text(result))

    async def _verify_outcome(self) -> None:
        """A popup's parent can still show the old value in the dispatch result. Read once after
        the turn, only in the explicitly shared app, through the same gate and worker as other reads.
        Never choose an app from window text or a model response.
        """
        outcome = getattr(self._authorize, "outcome", None)
        if not outcome or not outcome.shared_app or not outcome.needs_readback() or self._toolkit is None:
            return
        code = f"computer.app({outcome.shared_app!r}).read(view='tree', full=True)"
        if await self._authorize.may_look(code) is not None:
            outcome.saw("", final=True)
            return
        if self._authorize.outcome is not outcome:
            return
        result = await self._toolkit.call(GATED_TOOL, {"title": "Verify final state", "code": code})
        if self._authorize.outcome is outcome:
            outcome.saw(_content(result), final=True)

    def _asked_for(self) -> str | None:
        """The user's own words, which the session gives on the run's authorizer: the request itself starts with a
        preamble naming its language (#292) and may start with hints (#291), so the words are not cut out of it."""
        return (getattr(self._authorize, "asked_for", "") or "").strip() or None

    async def _take_first_look(self, listing: str | None,
                               hint: "open_first.Hint | None" = None) -> tuple[dict, dict] | None:
        """The bridge's read of the one running app the request names (first_look.py), as the model's own call and
        that call's reply, or None. Checked and run as the model's own computer_use call would be, so the overlay shows
        it, the run's limits, pause and stop apply, and its element numbers count as the model's.

        With a hint from the ear (open_first.py) naming a closed app the request names, the same read opens it first;
        the reply then says Vayun made the call. When opening was the whole request and it opened, nothing is
        given: the run ends with no model call (``_opened_only``)."""
        request = self._asked_for()
        apps = running_apps(listing) if listing else []
        opening = (open_first.choose_open(hint.app, request, apps, getattr(self._refresher, "closed_apps", []))
                   if hint is not None and request else None)
        app = opening or (choose_app(apps, request) if request else None)
        if app is None or self._toolkit is None:
            # Why there was none, in counts only: the apps with a window, and whether the request could be read.
            self._mark("first_look", ok=None, windowed=sum(1 for _, windows, _ in apps if windows > 0),
                       request=request is not None)
            return None
        code, title = look_code(app), f"{'Open' if opening else 'Read'} {app}"
        started = time.monotonic()
        call = await screen({"title": title, "code": code}, self._look_authorize(), self._offers_watch,
                            self._offers_plan)
        if not isinstance(call, Call):
            self._mark("first_look", ok=False, refused=True)
            return None
        output = await self._toolkit.call(GATED_TOOL, dict(call.arguments))
        ok = bool(getattr(output, "success", False))
        self._mark("first_look", ok=ok, ms=round((time.monotonic() - started) * 1000, 1), chars=len(_content(output)),
                   **({"opened": True, "only": hint.only} if opening else {}))
        content = _content(output)
        if opening and content.strip():
            content += open_first.OPENED_NOTE.format(app=app)
        if opening and ok and hint.only:
            self._opened_only = app  # the run ends with no model call; the exchange is kept for a follow-up
        # Given even when the read failed: the model sees the failure and the toolkit's notes, as for its own read.
        # A reply with nothing in it is not given: some providers refuse an empty tool result.
        return exchange(call.code, call.title, content) if content.strip() else None

    def took_first_look(self) -> tuple[dict, dict] | None:
        """The first look not yet given to the model, once (the agent's first-look rail gives it)."""
        look, self._look = self._look, None
        return look

    def _look_authorize(self) -> Authorize:
        """What asks about the first look: the run's authorize, as the model's computer_use calls are asked here."""
        return lambda title, code: self._authorize(title, code)

    def _mark(self, event: str, **fields) -> None:
        """A line in the run log, where the agent keeps one (JiuwenAgent)."""

    def _gives_apps(self) -> bool:
        """Whether this run's request is given the apps listed at its start (restart.py): every run of this agent but
        one that started early."""
        return not self._started_early()

    def _started_early(self) -> bool:
        """Whether this run started on a sentence's first words, which may be meant for somebody else: until the
        sentence ends as a request, the model is given nothing the bridge read or did for it (JiuwenAgent)."""
        return False

    async def _task_ended(self) -> None:
        """A task ended (answered or failed): what its code left running in the worker ends with it."""
        if not self._task_going:
            await self._worker.clear()

    async def clear(self) -> None:
        """Reset the driver's worker if anything ran in it since its last reset: a stop with no task going."""
        await self._worker.clear()

    async def _built(self):
        """The agent, built on first use in a worker thread: the build takes seconds (3.2 s on the desktop),
        and on the event loop it held up everything else meanwhile, the session's watch for your mouse and
        keyboard and a pause or a stop included.

        Runs that come during the build wait for that one build, not a second one. A stop cancels only the
        run's wait: the build goes on in its thread (a thread cannot be interrupted) and the next run uses the
        agent it leaves. ``_build`` only returns the agent, so nothing can take it while it is half made: the
        future's result is kept in ``_agent``, on the event loop, once the build has ended. A run that comes in
        the same loop step as that end may be given the result through the shield while ``_agent`` is still
        None, which is the same agent. A build that fails is tried again by the next run.
        """
        if self._agent is not None:
            return self._agent
        self.warm()
        return await asyncio.shield(self._building)

    def warm(self) -> None:
        """Start the build now unless an agent is built or being built. It looks at nothing on screen and acts on
        nothing. A build that fails is tried again by the next run."""
        if self._agent is None and self._building is None:
            self._building = asyncio.ensure_future(asyncio.to_thread(self._build))
            self._building.add_done_callback(self._build_ended)

    def _build_ended(self, building: asyncio.Future) -> None:
        self._building = None
        # The error is taken here too: a run stopped during the build no longer waits for it.
        if not building.cancelled() and building.exception() is None:
            self._agent = building.result()
            self._connect_driver()

    def _connect_driver(self) -> None:
        """Start the driver connection now that the agent is built (``warm``, when the bridge starts), instead of at the
        first task's first call: on the Mac that task listed the apps in 0.70 s against 0.46 s for later ones, the
        difference being the driver's server starting (run logs, 2026-12-22). Starting it reads nothing and acts on
        nothing: it starts the driver's local server and asks it for its tools. A failure is left to the first call,
        which meets it again and tells the model as before."""
        start = getattr(getattr(self._toolkit, "connection", None), "start", None)
        if callable(start):
            asyncio.ensure_future(start()).add_done_callback(_connect_failed)

    def _config(self):
        from computer_use_agent import AgentConfig, RoutingConfig

        # Routing is off so that computer_use is the only tool that can act,
        # which makes it the only tool the authorize rail has to guard.
        # The agent's own wait for an idle desktop stays off: typing the task counts as input
        # to it, and nothing outside can end that wait. Vayun pauses instead (hands_off.py).
        config = AgentConfig(pause_on_user_input=False, routing=RoutingConfig(enabled=False),
                             allow_global_input=not background_input(self._env))
        return with_prestart(config, self._env)

    async def close(self) -> None:
        building = self._building
        if building is not None:  # an agent still being built is closed once it is
            try:
                await asyncio.gather(asyncio.shield(building), return_exceptions=True)
            except asyncio.CancelledError:  # the close itself was cancelled: close the agent when it is built
                building.add_done_callback(self._close_when_built)
                raise
        agent, self._agent = self._agent, None
        if agent is not None:
            await agent.close()

    def _close_when_built(self, building: asyncio.Future) -> None:
        """The close a cancelled ``close()`` put off: done only if the agent it built is still kept and no run
        has taken it meanwhile (a run that started during the build goes on with it)."""
        if building.cancelled() or building.exception() is not None:
            return
        if self._agent is not building.result() or self._runs:
            return
        asyncio.ensure_future(self.close()).add_done_callback(_close_failed)

    def _build(self):
        """The agent, made in a worker thread (``_built``), which keeps it."""
        settings = from_env(self._env)
        try:
            send_openjiuwen_logs_to_root()
            from computer_use_agent import create_agent
        except ModuleNotFoundError as error:
            raise AgentFailed(NOT_INSTALLED) from error
        driver_patches.require()
        agent = create_agent(
            self._model(settings),
            config=self._config(),
            # openJiuwen adds its own prompt sections in Chinese unless told otherwise.
            language="en",
            on_event=lambda kind, data: self._on_event(kind, data),
            rails=[_list_apps_rail(lambda: self._refresher),
                   _authorize_rail(lambda title, code: self._authorize(title, code), lambda: self._offers_watch)],
        )
        self._refresh_apps(getattr(agent, "toolkit", None))
        return agent

    def _refresh_apps(self, toolkit, mark=lambda event, **fields: None) -> None:
        """List the apps before a task's first computer_use call (the list-apps rail), and once more after
        a call meets an app that restarted (restart.py): the toolkit's computer_use goes through its ``call``."""
        if toolkit is None or not hasattr(toolkit, "call") or not hasattr(toolkit, "connection"):
            return
        authorize = lambda: self._authorize  # noqa: E731 - read at each listing: the run's own
        # The connection is looked up at each call: it is the toolkit's, which may replace it.
        self._refresher = Refresher(toolkit.call, lambda name, inputs: toolkit.connection.call(name, inputs),
                                    authorize, mark)
        refreshed = self._refresher.call
        # The driver kills the worker running a call that was cut or stopped (code_loop.py): read at each reset.
        self._toolkit = toolkit
        self._worker.set_reset(self._new_session(lambda: toolkit.connection.call(RESET_TOOL, {})))
        toolkit.call = lambda name, inputs: self._limited_call(refreshed, name, inputs)

    def _new_session(self, reset: Callable[[], Any]) -> Callable[[], Any]:
        """``reset``, counting a new driver session first: once asked for, the old numbers are not trusted, even if
        the driver does not confirm the reset."""
        def renew() -> Any:
            self.session += 1
            return reset()
        return renew

    def _driver_renewed(self) -> None:
        """Count a new driver session for what does not go through ``Worker.reset``: the toolkit's connection replaced,
        or its MCP session restarted, or the connection about to reset the worker by itself before this call (it does
        after a cancelled call: computer_use_agent/connection.py ``_needs_reset``). Each counted once."""
        connection = getattr(self._toolkit, "connection", None)
        session = getattr(connection, "session", None)
        if session is not None:
            driver = hash((id(connection), id(session)))
            if self._driver is not None and driver != self._driver:
                self.session += 1
            self._driver = driver
        self_reset = getattr(connection, "_needs_reset", False) is True
        if self_reset and not self._self_reset:
            self.session += 1
        self._self_reset = self_reset

    async def _limited_call(self, call, name: str, inputs: Any, plan_step: bool = False) -> Any:
        """The model's computer_use call, through ``call``: cancelled at code_loop's limit or when the run is paused
        or stopped, the driver's worker then reset (``reset``), and the model told so in the tool's own failure
        shape."""
        if name != GATED_TOOL:
            return await call(name, inputs)
        code = inputs.get("code") if isinstance(inputs, dict) else None
        self._driver_renewed()
        if not plan_step and isinstance(code, str) and self.ledger.stale(code):
            # Numbers of an earlier session, or of an app the model had no read of in this one when it planned the
            # call (a read in this same code included): run_plan's steps are checked by the plan (plan_runner).
            from openjiuwen.core.foundation.tool.schema import ToolOutput

            return ToolOutput(success=False, data={"content": STALE_IDS}, error=STALE_IDS)
        session = self.session
        check_step = getattr(self._authorize, "before_dispatch", None)
        outcome = await limited(lambda: call(name, inputs),
                                code if isinstance(code, str) else "", getattr(self._authorize, "held", None),
                                offers_watch=self._offers_watch, plan_step=plan_step,
                                worker=self._worker, before_dispatch=check_step)
        # The first result the model gets after a new driver session says so, whatever made it (a reset of the worker,
        # a connection replaced): a brain that hands out a reply's actions one by one stops its queue there.
        told = not plan_step and self.ledger.notice()
        if not isinstance(outcome, Cut):
            note = self._worker.cleared_note()
            if not plan_step and session == self.session and isinstance(code, str):
                self._given(code, _content(outcome))
            if told:
                note = RENUMBERED_SAID if note is None else f"{note} {RENUMBERED_SAID}"
            return _with_note(outcome, note)
        from openjiuwen.core.foundation.tool.schema import ToolOutput

        note = f"{outcome.note} {RENUMBERED_SAID}" if told else outcome.note
        return ToolOutput(success=False, data={"content": note}, error=note)

    def _given(self, code: str, text: str) -> None:
        """A result that the model is given at its next call."""
        self.ledger.given(code, text)

    @property
    def session(self) -> int:
        """The driver session: counted up at each reset of the worker, and when the connection is replaced."""
        return self.ledger.session

    @session.setter
    def session(self, value: int) -> None:
        while self.ledger.session < value:
            self.ledger.renew()

    def ids_current(self, app: object = None) -> bool:
        """Whether the model planned on a read of this app (or of any, when None) in the driver session now
        (run_plan's ``Watch``)."""
        self._driver_renewed()
        return self.ledger.current(plan_app(app))

    def _model(self, settings: ModelSettings):
        from computer_use_agent.resilience import install_stream_retry
        from openjiuwen.core.foundation.llm import Model, ModelClientConfig, ModelRequestConfig

        from . import gemini_client  # noqa: F401 - registers GEMINI_CLIENT with openJiuwen before the model is made

        key = self._env[settings.api_key_env] if settings.api_key_env else KEYLESS
        headers, thinking = None, {}
        # Only when set: the other providers' config stays as it was, whatever fields this openJiuwen accepts.
        profile = {"endpoint_profile": settings.endpoint_profile} if settings.endpoint_profile else {}
        if settings.client_provider == ANTHROPIC_CLIENT and checks_thinking_history(settings.model):
            headers, thinking = {"anthropic-beta": THINKING_BINDING_BETA}, {"thinking": DROP_OUTDATED_THINKING}
        model = Model(
            model_client_config=ModelClientConfig(
                client_provider=settings.client_provider, api_base=settings.api_base, api_key=key,
                custom_headers=headers, **profile,
            ),
            model_config=ModelRequestConfig(model=settings.model, max_tokens=settings.max_tokens, **thinking,
                                            **reasoning_request(settings, self._env),
                                            **routing_request(settings, self._env)),
        )
        install_stream_retry(model)
        self._screenshots.install(model)
        return model


def _close_failed(closing: asyncio.Future) -> None:
    """A close nobody awaits: its error is logged, not left for asyncio to report as never retrieved."""
    if not closing.cancelled() and closing.exception() is not None:
        _LOG.warning("Closing the agent after its build failed: %s", type(closing.exception()).__name__)


PRESTART = "COMPUTER_USE_PRESTART_WORKER"  # the driver's switch (patch 0008): a clean worker after each reset


def with_prestart(config, env, platform: str = sys.platform):
    """``config`` (computer-use's ``AgentConfig``) with the driver told to start the next clean worker, and its native
    connection, right after each reset (scripts/computer-use-patches/0008). Every task ends with a reset, so the next
    task's first call no longer waits for a worker to start: on the Mac the first step after a reset took about 235 ms
    instead of 515 ms (2026-12-22, 4 alternating sets of 4). The prestarted worker runs no code until a call comes.
    A value set where the bridge starts wins, as the driver's other COMPUTER_USE_ settings do.

    Not on Windows: there the prestarted worker's native driver would start before the session's input guard is
    set (it is set around each call), so a held drag cut by a pause or a stop would rest on the worker's own
    clean-up alone."""
    if PRESTART in env or platform == "win32":
        return config
    import dataclasses

    mcp = config.mcp_config()
    return dataclasses.replace(config, mcp=dataclasses.replace(mcp, env={**mcp.env, PRESTART: "1"}))


def _connect_failed(starting: asyncio.Future) -> None:
    """A connection started early that did not start: the task's first call meets it again. Its type only is logged:
    an error's words can carry a path."""
    if not starting.cancelled() and starting.exception() is not None:
        _LOG.info("Starting the driver connection early failed: %s", type(starting.exception()).__name__)


def send_openjiuwen_logs_to_root() -> None:
    """Stop openJiuwen writing ./logs files, which nothing scrubs, and a second copy of each console line."""
    from openjiuwen.core.common.logging.log_config import configure_log_config

    configure_log_config(OPENJIUWEN_LOGS)


def _content(output: Any) -> str:
    data = getattr(output, "data", None)
    content = data.get("content") if isinstance(data, dict) else None
    return content if isinstance(content, str) else ""


def _with_note(output: Any, note: str | None) -> Any:
    """The tool's output with ``note`` before its text (the toolkit's ToolOutput: data["content"])."""
    data = getattr(output, "data", None)
    if note is not None and isinstance(data, dict) and isinstance(data.get("content"), str):
        data["content"] = f"{note}\n\n{data['content']}"
    return output


async def screen(arguments: object, authorize: Authorize, offers_watch: bool = False, offers_plan: bool = False) -> Call | str:
    """The call to run, as it was checked, or the note the model is told in its place.

    Code that code_check.py refuses (an own tool called in the code, what computer_use code may not use, clicks in a
    loop that reads the screen) is not asked about."""
    try:
        call = read_call(arguments)
        if call is None:
            return UNREADABLE
        note = check(call.code, offers_watch, KNOWN, offers_plan)
        if note is not None:
            return note
        note = await authorize(call.title, call.code)
    # openJiuwen logs a rail's error and runs the call anyway, so a check that fails must refuse it here.
    except Exception:
        _LOG.exception("The check before a computer_use call failed")
        return CHECK_FAILED
    return call if note is None else note


def _list_apps_rail(refresher):
    """A rail, placed before the authorize rail, that lists the apps before a task's first computer_use
    call (restart.Refresher.before_call): nothing then runs between a call's yes and its dispatch."""
    from openjiuwen.core.single_agent.rail.base import AgentRail, ToolCallInputs

    class ListAppsRail(AgentRail):
        async def before_tool_call(self, ctx):
            inputs = ctx.inputs
            current = refresher()
            if current is not None and isinstance(inputs, ToolCallInputs) and inputs.tool_name == GATED_TOOL:
                await current.before_call()

    return ListAppsRail()


def _authorize_rail(authorize: Authorize, offers_watch: Callable[[], bool] = lambda: False, offers_plan: bool = False):
    """A rail that asks before each computer_use call and skips a refused one; ``offers_watch`` says whether
    the model has watch_and_click, read at each call, ``offers_plan`` whether it has run_plan (the default agent)."""
    from openjiuwen.core.foundation.llm import ToolMessage
    from openjiuwen.core.single_agent.rail.base import AgentRail, ToolCallInputs

    class AuthorizeRail(AgentRail):
        async def before_tool_call(self, ctx):
            inputs = ctx.inputs
            if not isinstance(inputs, ToolCallInputs) or inputs.tool_name != GATED_TOOL:
                return
            outcome = await screen(inputs.tool_args, authorize, offers_watch(), offers_plan)
            if isinstance(outcome, Call):
                # openJiuwen runs these in place of the arguments it was sent, which it would repair if broken.
                inputs.tool_args = as_sent(outcome, inputs.tool_args)
                return
            note = outcome
            # The shared rail contract for rejecting a call: the tool body is
            # skipped and the model is given this result in its place.
            call_id = str(getattr(inputs.tool_call, "id", "") or "")
            ctx.extra["_skip_tool"] = True
            inputs.tool_result = {"error": note}
            inputs.tool_msg = ToolMessage(content=note, tool_call_id=call_id)

    return AuthorizeRail()
