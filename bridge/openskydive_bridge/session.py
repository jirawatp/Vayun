"""Carries out the app's commands against one agent, one task at a time."""

import asyncio
import base64
import binascii
import inspect
import logging
import sys
from collections import OrderedDict
from typing import TYPE_CHECKING, Callable
from uuid import uuid4

from .agent_port import AgentPort
from .arbiter import (VOICE, VOICE_HOLDS, VOICE_SOFT, Arbiter, new_instruction, pause_button, resume_button, stop, user_input, voice_pause,
                      voice_resume, voice_resume_after_hands, voice_soft_hold)
from .app_notes import with_app_notes
from .authorizer import YOU_MOVED, Authorizer
from .confirmation import Confirmations
from .early_speech import STARTED
from .opening import FEWEST_CALLS, look_code
from .driver import NO_TASK, Driver, Driving
from .foreground import Foreground, Shower
from .gate import Gate
from .languages import language as picked_language
from .preamble import with_preamble
from .hands import READY_TIMEOUT as HANDS_TIMEOUT
from .keys import READY_TIMEOUT
from .protocol import Command, Event, StepAnswer
from . import live_openai, voice_screen
from .live_voice import ON_SCREEN, PRIVATE_REFUSAL, SAY_QUESTION, SAY_RESULT, WITHDRAWN, LiveVoice, VoiceHands
from .scope import OneApp, Scope
from .task_policy import NEW_TASK, TaskPolicy
from .hands_off import HandsOff
from .task_outcome import TaskOutcome
from .run import CALL_ENDED, Run, sends_input

if TYPE_CHECKING:
    from .textedit_save import TextEditSave

FRONT_WITHIN_S = 0.3  # the most that a task waits for the name of the app in front
BRAIN_PRIVATE = "Private mode is on, so the realtime model stopped. Run the task again: your own model runs it."

log = logging.getLogger(__name__)

WATCH_EVERY = 0.25  # how often to look for your mouse and keyboard while the agent works

# The Linux driver may bring an app forward and use the real mouse and keyboard for its input, and its receipt does not say so.
APP_INPUT_TAKES_OVER = sys.platform.startswith("linux")
DEFAULT_MODE = "act"
RECAP = 'Earlier in this task you were asked: "{request}". It ended with: "{summary}". Carry on from there.'
PAUSED_BY_USER = "Paused"
DRIVING_OFF = "This bridge cannot be driven by another agent"
RECENT_DRIVES = 20  # Match the MCP task history kept in RemoteState.
NO_LIVE_VOICE = "Cloud voice needs a configured provider outside Demo mode."
RUNNING_REFUSAL = "Cloud voice is turned on before a task, not while one runs"
# The voices under the one voice rule (``live_voice``): they start, steer, hold and answer. GPT-Live-1.2 ("gpt-live")
# is the conversation preview and is none of them.
EARS = ("qwen", "gemini", "openai", "openrouter")
# The pause your hands made while voice held the task (you spoke, or said 停): yours, so voice cannot let it go.
YOU_MOVED_WHILE_VOICE = "Paused: you used the mouse or keyboard while voice held the task. Say 继续 or press Resume"
VOICE_STEER_WAIT_S = 3.0  # how long a spoken change waits for the app to send it on
VOICE_ANSWER_WAIT_S = 2.0  # how long a spoken answer waits for the overlay to answer the question with it


def _textedit_save(mode: str, text: str) -> "TextEditSave | None":
    if sys.platform != "darwin":
        return None
    from .textedit_save import TextEditSave

    return TextEditSave.requested(mode, text)


def _with_recap(command: Command, text: str) -> str:
    """The follow-up, after what the app says the task asked for and how it ended, when it says."""
    request = command.fields.get("previous_request")
    summary = command.fields.get("previous_summary")
    if not isinstance(request, str) or not request.strip():
        return text
    summary = summary.strip() if isinstance(summary, str) and summary.strip() else "no summary"
    return RECAP.format(request=request.strip(), summary=summary) + "\n\n" + text


UI_PICTURES = "confirm_picture"  # the overlay shows a question's picture, and allows nothing without it


def _shows_pictures(command: Command) -> bool:
    ui = command.fields.get("ui")
    return isinstance(ui, list) and UI_PICTURES in ui


def _language_name(command: Command) -> str | None:
    """The language the person picked as "My language" in Settings, as the preamble names it; None for Automatic."""
    picked = picked_language(command.fields.get("language"))
    return picked.name if picked is not None else None


def _with_notes(command: Command, text: str, scope: Scope) -> str:
    """The request with the notes of the apps it is for, from those the app sent with it."""
    notes = command.fields.get("notes", {})
    return with_app_notes(scope.notes_for(notes, text, command.fields.get("front_app", "")), text)


# How a voice request ends that is over as its task begins (``LiveVoice.held_at_start``).
ENDS_AT_START: dict[str | None, Callable[[Run], None]] = {"stop": Run.stopped, WITHDRAWN: Run.withdrawn}


def _shown_when_refused(mode: str, run: Run) -> Callable[[str, str], None]:
    """How a step the gate refuses still reaches the user: as the plan, as guidance, or not at all."""
    if mode == "dry":
        return lambda title, code: run.planned(title)
    if mode == "guide":
        return run.guided
    return lambda title, code: None



DEVICE_FAILED = ("Cloud voice stopped. Allow Microphone in System Settings → Privacy & Security, check audio devices, "
                 "then turn Cloud voice on again.")
# Windows asks desktop apps no question: the switch for all of them in Settings decides.
DEVICE_FAILED_WINDOWS = ("Cloud voice stopped. Turn on \"Let desktop apps access your microphone\" in Settings → Privacy & "
                         "security → Microphone, check audio devices, then turn Cloud voice on again.")
PLATFORM = sys.platform


def device_failure(reason: object, denied: object) -> str:
    """What the panel says when the core's microphone or speaker stopped: the permission text only for a denial
    (or a core too old to say why), else the core's reason (echo cancellation that would not start, a device that
    went away), which the permission text used to hide."""
    if denied is True or not isinstance(reason, str) or not reason.strip():
        return DEVICE_FAILED_WINDOWS if PLATFORM == "win32" else DEVICE_FAILED
    text = " ".join(reason.split())[:240].rstrip(" .")
    return f"Cloud voice stopped: {text}. Check audio devices, then turn Cloud voice on again."

class Session:
    def __init__(
        self,
        agent: AgentPort,
        emit: Callable[[Event], None],
        confirm: bool = True,
        confirm_all: bool = False,
        keys_timeout: float = READY_TIMEOUT,
        hands_off: HandsOff | None = None,
        watch_every: float = WATCH_EVERY,
        screen: tuple[float, float] | None = None,
        driving: Driving | None = None,
        *,
        scope: Scope,
        hands_off_factory: Callable[[], HandsOff] | None = None,
        fixed_input_settings: bool = False,
        foreground: Foreground | None = None,
        front_title: Callable[[], str | None] | None = None,
        show: Shower | None = None,
        hands_timeout: float = HANDS_TIMEOUT,
        on_app_gone: Callable[[], None] = lambda: None,
        live_voice: Callable[[VoiceHands, Callable[[Event], None]], LiveVoice] | None = None,
        task_model: tuple[str, bool] | None = None,
        bar: bool = False,
    ):
        self._agent = agent
        self._task_model = task_model
        self._brain_stopped = False  # Private mode came on while this bridge's agent is a realtime brain
        self._scope = scope
        self._app_is_gone = False
        self._on_app_gone = on_app_gone
        self._asked: tuple[str, str, str] | None = None  # the last question asked: (task, id, words)
        self._emit = self._to_the_app(emit)
        self._confirm = confirm
        self._confirm_all = confirm_all
        self._fixed_input_settings = fixed_input_settings or isinstance(scope, TaskPolicy)
        self._keys_timeout = keys_timeout
        self._bar = bar  # whether the app's bar is over the screen, where a click could land on it
        self._hands_timeout = hands_timeout
        self._hands_off = hands_off
        self._hands_off_factory = hands_off_factory
        if hands_off is not None and hands_off_factory is None:
            self._hands_off_factory = lambda: hands_off  # reuse an injected monitor when switched back on
        self._watch_enabled = asyncio.Event()
        self._watch_every = watch_every
        self._screen = screen
        self._driving = driving
        self._foreground = foreground
        self._front_title = front_title  # the front window's title, where ``foreground`` cannot name its app (Windows)
        self._show = show  # brings the app a task acts on forward in Act mode; None in the demo
        self._driver: Driver | None = None
        self._mode = DEFAULT_MODE
        # The overlay's Background mode: Act in every way (gate, questions), except that the app a task acts on is not
        # brought forward and your mouse and keyboard never pause it: you go on using the computer while it works. Steps
        # that take over the real mouse and keyboard still ask first (the gate). Sent with start, drive and set_mode;
        # absent means Act.
        self._background = False
        self._conversations: dict[str, str] = {}
        self._recent_drives: OrderedDict[str, None] = OrderedDict()
        self._confirmations = Confirmations()
        self._arbiter = Arbiter(confirming=lambda: self._confirmations.waiting)
        self._run: Run | None = None
        self._authorize: Authorizer | None = None
        self._worker: asyncio.Task | None = None
        self._commands = {
            "start": self._start,
            "follow_up": self._follow_up,
            "stop": self._stop,
            "pause": self._pause,
            "resume": self._resume,
            "answer": self._answer,
            "set_mode": self._set_mode,
            "keys_ready": self._keys_ready,
            "pointer_ready": self._pointer_ready,
            "hands_ready": self._hands_ready,
            "drive": self._drive_task,
            "step": self._step,
            "finish": self._finish,
            "set_live_voice": self._set_live_voice,
            "voice_pcm": self._voice_pcm,
            "voice_device_failed": self._device_failed,
            "voice_queue_cancel": self._voice_queue_cancel,
            "voice_refused": self._voice_refused,
            "voice_sound": self._voice_sound,
            "private_mode": self._private_mode,
            "input_settings": self._input_settings,
        }
        # The overlay's switches for pictures to cloud voice (set_live_voice), off until it turns voice on with them.
        self._voice_screen = self._voice_screen_idle = False
        # The Settings switch "Approve confirmations by voice", given with the overlay's switch (on by default in Settings): off here until the overlay says it is on.
        self._voice_answers = False
        self._private = False  # Private mode chosen since this bridge started (its scope is still the one it started with)
        # The words of the last task, typed or said, once it ended by itself with its answer: a sentence said while it
        # ran may follow it (live_voice). "" after a stop, a failure, a driven task or a task that never began.
        self._last_request = ""
        self._asked_for = ""  # the words of the task being begun
        self._voice_steers: list[tuple[str, str, asyncio.Future]] = []  # spoken changes handed to the app, not yet sent
        self.live: LiveVoice | None = live_voice(self._voice_hands(), emit) if live_voice is not None else None

    async def handle(self, command: Command) -> None:
        if isinstance(self._scope, TaskPolicy):
            # Bind the bridge to its first task. Neither a new start nor an unknown recap can reuse it.
            if ((command.type == "start" and self._conversations)
                    or (command.type == "follow_up" and command.task not in self._conversations)):
                await self._halt()
                self._emit(Event("failed", {"task": command.task, "reason": NEW_TASK, "detail": "nothing changed"}))
                return
            if command.type == "answer" and command.task not in self._conversations:
                return
        await self._commands[command.type](command)

    def _to_the_app(self, emit: Callable[[Event], None]) -> Callable[[Event], None]:
        """``emit``, for as long as the app reads what it writes.

        When writing fails the app is gone (ended by force, say): the current run is stopped there and then, before
        its agent can make another call, and nothing more is written. Raising instead would reach code that is
        handling the stop itself, and turn the cancellation into an error the agent takes as one failed call.
        No run begins after that either (``_begin``)."""

        def send(event: Event) -> None:
            if self._app_is_gone:
                return
            if event.type == "confirm":  # the question on screen now, which voice may be told of (``_open_question``)
                self._asked = (event.fields.get("task", ""), event.fields.get("id", ""), event.fields.get("question", ""))
                if self._driver is not None and (step_id := self._driver.current_step_id):
                    event = Event("confirm", {**event.fields, "step_id": step_id})
            try:
                emit(event)
            except OSError as error:
                self._app_is_gone = True
                log.warning("The app no longer reads the bridge (%s): stopping the task", type(error).__name__)
                self._app_gone()
                return
            if event.type == "confirm" and self.live is not None:
                read_out = SAY_QUESTION + ("" if self._voice_answers else ON_SCREEN)
                self.live.say(read_out, self._asked[2], self._asked_for)

        return send

    def _app_gone(self) -> None:
        if self._run is not None and not self._run.ended:
            self._arbiter.signal(stop())
        if self._worker is not None:
            self._worker.cancel()
        self._on_app_gone()

    async def close(self) -> None:
        """Stop whatever is running; call when the app goes away.

        The app may be gone already (ended by force): then telling it fails, and the run is stopped all the same.
        """
        try:
            await self._halt()
        except OSError as error:
            log.info("Stopped the task; the app could not be told (%s)", type(error).__name__)
        if self.live is not None:
            try:
                await self.live.turn_off(why="bridge_closing")
            except OSError as error:
                log.info("Turned cloud voice off; the app could not be told (%s)", type(error).__name__)
        if self._driver is not None:
            await self._driver.close()

    def _outcome(self, text: str) -> TaskOutcome | None:
        # These checks parse macOS accessibility roles and Calculator's two-line display.
        if self._mode != "act" or sys.platform != "darwin":
            return None
        app = self._scope.name if isinstance(self._scope, OneApp) else None
        return TaskOutcome(text, app)

    def _take_mode(self, command: Command) -> None:
        self._mode = command.mode
        self._background = command.fields.get("background") is True

    async def _start(self, command: Command) -> None:
        self._take_mode(command)
        self._conversations[command.task] = uuid4().hex
        await self._ask(command, command.text)

    async def _ask(self, command: Command, text: str) -> None:
        """Runs a request; ``text``: its words, with what came before them when the agent has no memory of it."""
        # A local start or follow-up now owns this conversation, even if its id was used for Drive.
        self._recent_drives.pop(command.task, None)
        self._asked_for = command.text  # as typed or said: once done, a sentence said while it ran may follow it
        expect_more = getattr(self._agent, "expect_more", None)
        early = command.fields.get("early") is True and expect_more is not None
        if early:
            await self._halt()  # before the agent is told: ending a run clears what it was listening to
            text = FEWEST_CALLS + STARTED + text
        if expect_more is not None:
            expect_more(command.text if early else None)
        if early:
            await self._look_first()
        request = with_preamble(self._mode, _with_notes(command, text, self._scope), command.text,
                                language=_language_name(command))
        await self._begin(command.task, self._scope.instructions(request), self._agent, pictures=_shows_pictures(command),
                          save=_textedit_save(self._mode, command.text))

    async def _look_first(self) -> None:
        """Names the app in front to an agent that looks before it asks a model, when the task may see that app."""
        look_first = getattr(self._agent, "look_first", None)
        if look_first is None:
            return
        if self._foreground is None and self._front_title is not None:
            try:
                title = await asyncio.wait_for(asyncio.to_thread(self._front_title), FRONT_WITHIN_S)
            except TimeoutError:
                title = None
            look_first(None, title)
            return
        try:
            app = await asyncio.wait_for(asyncio.to_thread(self._front_app), FRONT_WITHIN_S)
        except TimeoutError:
            app = None  # the task goes on without: a stop or a pause waits behind this
        look_first(app if app is not None and self._scope.refusal(look_code(app)) is None else None)

    def _front_app(self) -> str | None:
        front = None if self._foreground is None else self._foreground.front()
        return None if front is None else self._foreground.name(front)

    def _ends_sentence(self, command: Command) -> bool:
        """Whether this is the whole of the sentence that began the task, from voice; the agent's sentence is then marked
        so. What the user types meanwhile is a change like any other."""
        speech = getattr(self._agent, "speech", lambda: None)()
        said = any(task == command.task and text == command.text.strip() for task, text, _ in self._voice_steers)
        if speech is None or not said:
            return False
        speech.ended = command.text
        return True

    def _steer(self, command: Command) -> bool:
        """A new instruction for the running task (a ``follow_up`` for it), typed or said: whether the agent took it.
        A question open now is withdrawn, answered no; the app hears ``steer`` taken or not_taken."""
        instruction = self._scope.instructions(_with_notes(command, command.text, self._scope))
        whole = self._ends_sentence(command)
        if self._arbiter.signal(new_instruction(instruction)):
            goes_on = getattr(self._agent, "goes_on", None)
            if goes_on is None or self._confirmations.waiting or not goes_on():
                self._confirmations.withdraw()
            self._authorize.outcome = self._outcome(command.text)
            self._authorize.save = _textedit_save(self._mode, command.text)
            if whole:
                self._run.asked_for = self._asked_for = command.text
            self._run.say("steer", state="taken")
            return True
        self._run.say("steer", state="not_taken")
        return False

    async def _follow_up(self, command: Command) -> None:
        # The task is still running. An agent that takes instructions mid-run carries on with this one at
        # its next model call, in the same run (no "stopped", the step numbers go on). A question open now
        # was asked for the old instruction: it is withdrawn, answered no, never taken as a yes; a pause
        # stays. An agent that cannot take one (classic, a driven task), or a run being stopped, goes on as
        # it was: the app says so, and nothing is started over. Words the app typed while the task ran
        # ("steer") are never a new run, also when the run has ended meanwhile.
        if self._running() and self._run.task == command.task:
            self._voice_steer_sent(command, self._steer(command))
            return
        if command.fields.get("steer") is True:
            self._emit(Event("steer", {"task": command.task, "state": "not_taken"}))
            self._voice_steer_sent(command, False)
            return
        text = command.text
        if command.task not in self._conversations:
            # A bridge started after the task began (for example after a model change)
            # has no memory of it, so the app says what came before.
            self._conversations[command.task] = uuid4().hex
            text = _with_recap(command, text)
        await self._ask(command, text)

    def _voice_steer_sent(self, command: Command, taken: bool) -> None:
        """The app sent a change on: if it is the one voice handed it, voice hears whether the agent took it."""
        if command.fields.get("steer") is not True:
            return
        for task, text, answer in self._voice_steers:
            if task == command.task and text == command.text.strip() and not answer.done():
                answer.set_result(taken)
                return

    async def _drive_task(self, command: Command) -> None:
        """Start a task whose steps come from another agent, one step command at a time."""
        if self._driving is None:
            self._emit(Event("failed", {"task": command.task, "reason": DRIVING_OFF, "detail": "nothing changed"}))
            return
        self._take_mode(command)
        # Drive never uses model memory. Keep recent ids for follow-ups without growing for
        # the lifetime of the bridge or expiring conversations used by the local agent.
        self._recent_drives[command.task] = None
        self._recent_drives.move_to_end(command.task)
        if len(self._recent_drives) > RECENT_DRIVES:
            oldest, _ = self._recent_drives.popitem(last=False)
            del self._conversations[oldest]
        self._conversations[command.task] = uuid4().hex
        await self._begin(command.task, command.text, Driver(self._driving, pause_for_review=self._pause_for_review))

    def _pause_for_review(self, reason: str) -> None:
        """A service has asked for the user or a wait. Use the normal, visible button pause."""
        if self._arbiter.signal(pause_button(reason), running=self._running()) and self._authorize is not None:
            self._authorize.paused(by_your_input=False)

    async def _step(self, command: Command) -> None:
        driver = self._driver_of(command.task)
        if driver is None:
            if self._driving is not None:
                self._driving.answer(StepAnswer(command.id, "no_task", note=NO_TASK))
            return
        driver.step(command.id, command.title, command.code, risky=command.fields.get("risky", False),
                    holds=self._arbiter.epoch,
                    paused=self._arbiter.paused and self._arbiter.holder != VOICE_SOFT)

    async def _finish(self, command: Command) -> None:
        driver = self._driver_of(command.task)
        if driver is not None:
            driver.finish(command.summary)

    def _driver_of(self, task: str) -> Driver | None:
        """The driver of this task while it runs; None for a task the app's own agent runs, or none."""
        if not self._running() or self._run.task != task:
            return None
        return self._driver

    async def _stop(self, command: Command) -> None:
        await self._halt()
        # With no task going too: what an earlier task's code left running in the driver's worker ends.
        clear = getattr(self._agent, "clear", None)
        if callable(clear):
            cleared = clear()
            if inspect.isawaitable(cleared):
                await cleared

    async def _pause(self, command: Command) -> None:
        if self._arbiter.signal(pause_button(PAUSED_BY_USER), running=self._running()) and self._authorize is not None:
            self._authorize.paused(by_your_input=False)

    async def _resume(self, command: Command) -> None:
        if self._driver is not None and self._running():
            if command.task != self._run.task:
                return
            if reason := self._driver.resume_blocked():
                self._run.say("paused", reason=reason, resumable=True)
                return
        if not self._arbiter.signal(resume_button(), running=self._running()):
            return
        if self._driver is not None:
            self._driver.resumed()
        if self.live is not None:
            self.live.resumed_by_button()
        if self._authorize is not None:
            self._authorize.resumed()

    async def _answer(self, command: Command) -> None:
        if not self._running() or self._run.task != command.task or self._confirmations.pending(command.id) is None:
            return
        if self._hands_off is not None:
            self._hands_off.started()
        self._confirmations.answer(command.id, command.allow)

    async def _voice_pcm(self, command: Command) -> None:
        if self.live is None or not self.live.on or self._private or isinstance(self._scope, OneApp):
            return
        if len(command.pcm) != 856:  # exactly 320 mono PCM16 samples
            return
        try:
            frame = base64.b64decode(command.pcm, validate=True)
        except (ValueError, binascii.Error):
            return
        if len(frame) == 640:
            self.live.feed(frame)

    async def _voice_queue_cancel(self, command: Command) -> None:
        if self.live is not None:
            self.live.cancel_queue()

    async def _voice_refused(self, command: Command) -> None:
        """The overlay did not do what voice asked. Nothing to do: a spoken change or answer that was not sent on
        counts as not done after its wait (``VOICE_STEER_WAIT_S``, ``VOICE_ANSWER_WAIT_S``)."""

    async def _voice_sound(self, command: Command) -> None:
        if self.live is not None:
            self.live.set_sound(command.on)

    async def _device_failed(self, command: Command) -> None:
        if self.live is not None and self.live.on:
            await self.live.turn_off(device_failure(command.fields.get("reason"), command.fields.get("denied")))

    async def _input_settings(self, command: Command) -> None:
        """Apply one saved snapshot between decisions, without answering a question or releasing a pause."""
        if self._fixed_input_settings:
            return  # the packaged preview and restricted tasks keep their mandatory policy
        self._confirm, self._confirm_all = command.confirm_risky, command.confirm_all
        if not command.pause_on_input:
            self._watch_enabled.clear()
            self._hands_off = None
        elif self._hands_off is None and self._hands_off_factory is not None:
            self._hands_off = self._hands_off_factory()
            self._hands_off.started()
            self._watch_enabled.set()
        if self._running() and self._authorize is not None:
            self._authorize.update_input_settings(
                confirm=self._confirm, confirm_all=self._confirm_all, hands_off=self._hands_off,
            )

    async def _private_mode(self, command: Command) -> None:
        """The app's core says Private mode was chosen or left while this bridge runs: cloud voice goes off at once,
        and so does a realtime brain. Its run ends now with why, and this bridge asks it nothing more (the core starts
        another bridge, without the brain, for the next task)."""
        self._private = command.on
        if command.on and self.live is not None and self.live.on:
            await self.live.turn_off(PRIVATE_REFUSAL)
        if command.on and self._task_model is not None and self._task_model[1]:
            self._brain_stopped = True
            if self._running() and self._driver is None:
                self._run.failed(RuntimeError(BRAIN_PRIVATE))
                await self._halt()

    def _voice_refusal(self, command: Command) -> str:
        if not self._every_app_shown():
            return PRIVATE_REFUSAL
        if self._running():
            return RUNNING_REFUSAL
        provider = command.fields.get("voice_provider", "gemini")
        if provider == "gpt-live":
            if command.fields.get("voice_continuous") is not True:
                return "GPT-Live needs your permission to stream the microphone continuously."
            if self.live is None or provider not in self.live.providers:
                return "GPT-Live needs OPENAI_API_KEY outside Demo mode."
            if not live_openai.installed():
                return "For the GPT-Live preview, start with scripts/start.sh --gpt-live (bridge[gpt-live])."
        elif "voice_continuous" in command.fields:
            return "Continuous microphone streaming requires an explicit GPT-Live selection."
        if self.live is None:
            return NO_LIVE_VOICE
        return self.live.select_provider(provider) or self.live.missing_local()

    async def _set_live_voice(self, command: Command) -> None:
        """Cloud voice on or off. Only the overlay sends this, for its switch or as the person opens the bar: no remote action, MCP tool or
        voice intent can make the line, and Private mode refuses it."""
        if not command.on:
            self._voice_screen = self._voice_screen_idle = self._voice_answers = False
            if self.live is not None:
                self.live.answers = False
                await self.live.turn_off(why=str(command.fields.get("why") or "overlay"))
            else:
                self._emit(Event("live_voice", {"on": False, "connected": False, "spent_usd": 0.0, "reason": ""}))
            return
        if self.live is not None and self.live.on:
            return  # duplicate requests cannot switch providers or hide an active microphone
        refusal = self._voice_refusal(command)
        if refusal:
            self._emit(Event("live_voice", {"on": False, "connected": False, "spent_usd": 0.0, "reason": refusal}))
            return
        pictures = self.live.provider in (*EARS, "gpt-live")
        self._voice_screen = pictures and command.fields.get("voice_screen") is True
        self._voice_screen_idle = pictures and command.fields.get("voice_screen_idle") is True
        # Only the voices under the same rule (EARS) are told of the question and given the answer tool.
        self._voice_answers = self.live.provider in EARS and command.fields.get("voice_answers") is True
        self.live.answers = self._voice_answers
        self.live.set_sound(command.fields.get("voice_sound") is not False)
        # "My language" in Settings: each ear's speech recognition is told it, where its API takes a hint.
        self.live.language = picked_language(command.fields.get("language"))
        self.live.turn_on()

    def _voice_hands(self) -> VoiceHands:
        """What cloud voice may do: the pause button's pause and resume, a stop, a follow-up to the running task."""

        def pause() -> bool:
            changed = self._arbiter.signal(voice_pause(), running=self._running())  # takes over the speaking hold
            if changed and self._authorize is not None:
                self._authorize.paused(by_your_input=False)
            return changed

        def resume() -> bool:
            if self._arbiter.holder == "user_input":
                # Your hands' pause, gone on by your spoken words (the user's decision, 2026-12-21): as strong as
                # Resume, with the touch that paused it forgiven and no grace after it (``resumed_by_voice``).
                changed = self._arbiter.signal(voice_resume_after_hands(), running=self._running())
                if changed and self._hands_off is not None:
                    self._hands_off.resumed_by_voice()
            else:
                changed = self._arbiter.signal(voice_resume(), running=self._running())
            if changed and self._authorize is not None:
                self._authorize.resumed()
            return changed

        async def steer(text: str) -> bool:
            # The same path as an instruction typed while the task runs: the app sends it on as a follow_up with
            # "steer", so its own state has it (one at a time, a question held back meanwhile, kept with the task).
            # Taken only once that follow_up came and the agent took it; meanwhile the speaking hold stays, so the
            # agent does not go on with the old plan. The app may not send it (another change is on its way, your
            # hands have the desk): after VOICE_STEER_WAIT_S it was not taken, and voice says so.
            if not self._running():
                return False
            waiting = (self._run.task, text.strip(), asyncio.get_running_loop().create_future())
            self._voice_steers.append(waiting)
            self._emit(Event("voice_steer", {"task": waiting[0], "text": text}))
            try:
                return await asyncio.wait_for(asyncio.shield(waiting[2]), VOICE_STEER_WAIT_S)
            except TimeoutError:
                return False
            finally:
                self._voice_steers.remove(waiting)

        def release_soft_hold() -> bool:
            if self._arbiter.holder != VOICE_SOFT:
                return False
            # Hands on the desk in Act mode: they hold it now. Not while a question is open (your hands answer it), and
            # not in Guide or Dry run, where your hands do the work.
            hands_on = self._hands_pause() and self._hands_off.user_active()
            if hands_on and self._arbiter.signal(user_input(YOU_MOVED_WHILE_VOICE)):
                if self._authorize is not None:
                    self._authorize.paused(by_your_input=True)
                return False
            return self._arbiter.let_go_of_speaking()

        def soft_hold() -> bool:
            # While voice may answer the question on screen, the run already waits at it and does nothing. Speaking then
            # takes no hold: a hold while a question is open voids its answer (Authorizer), so a spoken yes would never
            # run. A spoken pause, stop or change still does what it does; with the switch off, nothing changes.
            if self._open_question() is not None:
                return False
            # A sentence that starts while the last one still holds keeps that hold: it is this sentence's to let go.
            return self._arbiter.signal(voice_soft_hold(), running=self._running()) or self._arbiter.holder == VOICE_SOFT

        def status() -> str:
            if not self._running():
                return "no task is running"
            return "a task is paused" if self._arbiter.paused else "a task is running"

        async def answer(request_id: str, allow: bool) -> bool:
            # The same path as the card's buttons: the overlay gets the answer and sends it as its button would, with
            # the button's checks (the question's picture on screen, no new instruction on its way), or not at all.
            # Answered so only once that answer came for this question; after VOICE_ANSWER_WAIT_S it was not.
            if self._open_question() is None or self._asked is None or self._asked[1] != request_id:
                return False
            waiting = self._confirmations.pending(request_id)
            if waiting is None:
                return False
            self._emit(Event("voice_answer", {"task": self._run.task, "id": request_id, "allow": allow}))
            try:
                return await asyncio.wait_for(asyncio.shield(waiting), VOICE_ANSWER_WAIT_S) is allow
            except TimeoutError:
                return False

        def progress() -> str:
            # Step titles are written from the screen: they go only with the task's picture switch (voice_screen).
            if not self._voice_screen or self.live.provider not in EARS:
                return ""
            step = self._run.last_step if self._running() else None
            if step is None:
                return "no step yet" if self._running() else ""
            n, title = step
            return f"{n} step{'s' if n != 1 else ''} so far; the last one: {title}"

        return VoiceHands(
            running=self._running, status=status, pause=pause, resume=resume, stop=self._halt, withdraw=self._withdraw, steer=steer,
            last_request=lambda: self._last_request,
            soft_hold=soft_hold,
            release_soft_hold=release_soft_hold,
            # The screen goes only when the user turned it on with voice, for a task that runs and is not paused,
            # never while one app is shared (Private mode). Not while the task is paused either (the hold while the
            # user speaks is no pause: they may ask about it).
            may_show=self._may_show_task,
            paused=lambda: self._running() and self._arbiter.holder == VOICE,
            paused_by_other=lambda: (self._running() and self._arbiter.paused
                                     and self._arbiter.holder not in (*VOICE_HOLDS, "user_input")),
            paused_by_hands=lambda: self._running() and self._arbiter.paused and self._arbiter.holder == "user_input",
            # With no task: only with its own switch, and never in Private mode or while one app is shared.
            may_show_idle=self._may_show_idle,
            screen_enabled=self._screen_enabled,
            picture=self._voice_picture,
            progress=progress,
            question=self._open_question,
            answer=answer,
            asking=lambda: self._running() and self._confirmations.waiting,
            soft_held=lambda: self._running() and self._arbiter.holder == VOICE_SOFT,
            hear=getattr(self._agent, "hear", None),
        )

    def _open_question(self) -> tuple[str, str] | None:
        """The question on screen now, as (id, words), for voice to answer: only with the user's switch for it, for the
        running task, while it is open, and never while one app is shared (Private mode). Its words are written from
        the screen, so they go to the model only with the task's picture switch (as its progress does)."""
        asked = self._asked
        if (not self._voice_answers or asked is None or not self._running() or self._run.task != asked[0]
                or self._confirmations.pending(asked[1]) is None or not self._every_app_shown()):
            return None
        return asked[1], asked[2] if self._voice_screen else ""

    def _every_app_shown(self) -> bool:
        return not self._private and not isinstance(self._scope, OneApp)

    def _screen_enabled(self) -> bool:
        """A preview may negotiate video only for a current, explicitly shared voice session."""
        return (self.live is not None and self.live.on and self._every_app_shown()
                and (self._voice_screen or self._voice_screen_idle))

    def _may_show_task(self) -> bool:
        return (self._voice_screen and self._running() and self._arbiter.holder in (None, VOICE_SOFT)
                and self._screen_enabled())

    def _may_show_idle(self) -> bool:
        return self._voice_screen_idle and not self._running() and self._screen_enabled()

    async def _voice_picture(self) -> bytes | None:
        """The picture for a sentence (``voice_screen``): while a task runs, the newest one its model was given (of the
        window it may see; no new capture); while none runs, one read of the screen through the driver. None when
        neither may go now or there is none."""
        if self._may_show_task():
            pictures = getattr(self._agent, "pictures", None)
            return pictures.take() if pictures is not None else None
        if not self._may_show_idle():
            return None
        desktop = getattr(self._driving, "desktop", None)
        if desktop is None:
            return None
        # A read not back in time is left to finish, never cancelled: a call cancelled here would leave the driver's
        # worker running it (real_desktop.reset), in the way of a task that starts next.
        reading = asyncio.ensure_future(desktop.call(voice_screen.IDLE_TITLE, voice_screen.IDLE_CODE))
        done, _ = await asyncio.wait({reading}, timeout=voice_screen.IDLE_TIMEOUT_S)
        if not done:
            reading.add_done_callback(lambda task: task.cancelled() or task.exception())
            log.info("No picture for cloud voice: the screen read was not back in time")
            return None
        if reading.exception() is not None:
            log.info("No picture for cloud voice: %s", type(reading.exception()).__name__)
            return None
        result = reading.result()
        # A task may have started, or Private mode been chosen, while the screen was read: then it does not go.
        return voice_screen.picture_of_result(result) if self._may_show_idle() else None

    async def _set_mode(self, command: Command) -> None:
        self._take_mode(command)

    async def _keys_ready(self, command: Command) -> None:
        if self._running() and self._run.task == command.task:
            self._run.keys.ready()

    async def _pointer_ready(self, command: Command) -> None:
        if self._running() and self._run.task == command.task:
            self._run.bar.ready()

    async def _hands_ready(self, command: Command) -> None:
        if self._running() and self._run.task == command.task:
            self._run.hands.ready(command.agreement, command.ok)

    def _note_own_input(self, kind: str, data: dict) -> None:
        """The agent's own clicks and keys are not yours: they must not pause it."""
        if self._hands_off is None:
            return
        if kind == "tool_call" and sends_input(data):
            self._hands_off.acting()
        elif kind in CALL_ENDED:
            self._hands_off.acted()

    async def _watch(self, run: Run) -> None:
        """Pause the moment you use the mouse or keyboard, not only just before a step."""
        while not run.ended:
            if self._hands_off is None:
                await self._watch_enabled.wait()
            await asyncio.sleep(self._watch_every)
            if self._hands_off is None:
                continue
            self._hands_off.observe()  # busy or not: input that follows on from a start is traced through
            # Input while voice holds the task (the user speaking, or a spoken pause) turns that hold into your hands'
            # pause. Only a sentence begun after it (a spoken "继续" quoting the whole sentence) lets it go.
            free = (self._arbiter.free or self._arbiter.holder in VOICE_HOLDS) and not self._confirmations.waiting and not run.ended
            if free and self._hands_pause() and self._hands_off.user_active():
                why = YOU_MOVED_WHILE_VOICE if self._arbiter.holder in VOICE_HOLDS else YOU_MOVED
                if self._arbiter.signal(user_input(why)) and self._authorize is not None:
                    self._authorize.paused(by_your_input=True)

    def _hands_pause(self) -> bool:
        """Whether your mouse and keyboard pause the task now: always in Act; in Background only while a step that
        took them over runs (your decision, 2026-12-21); never in Guide or Dry run, where your hands do the work."""
        if self._mode != "act" or self._hands_off is None:
            return False
        return not self._background or (self._authorize is not None and self._authorize.taking_over_now)

    def _running(self) -> bool:
        return self._run is not None and not self._run.ended

    async def _begin(self, task: str, request: str, agent: AgentPort, *, pictures: bool = False,
                     save: "TextEditSave | None" = None) -> None:
        """``pictures``: the overlay that sent the task shows a question's picture (it said so in ``ui``)."""
        await self._halt()
        asked_for, self._asked_for, self._last_request = ("" if isinstance(agent, Driver) else self._asked_for), "", ""
        if self.live is not None:
            self.live.forget()  # a reply to words said before this task never acts on it, also if the last one never ran
        if self._app_is_gone:
            return  # nobody would see the run: it does not begin
        if self._brain_stopped and not isinstance(agent, Driver):
            self._emit(Event("failed", {"task": task, "reason": BRAIN_PRIVATE, "detail": "nothing changed"}))
            return
        self._driver = agent if isinstance(agent, Driver) else None
        run = Run(task, self._emit, self._keys_timeout, screen=self._screen, hands_timeout=self._hands_timeout)
        self._arbiter.begin(run.say, on_resume=self._resumed, steer=getattr(agent, "steer", None),
                            on_change=getattr(agent, "hold_changed", lambda event, by: None))
        authorize = Authorizer(
            run,
            Gate(self._mode, self._scope, self._confirm, self._confirm_all),
            self._confirmations,
            self._arbiter,
            on_refused=_shown_when_refused(self._mode, run),
            on_allowed=run.pointed if self._mode == "guide" else lambda title, code: None,
            hands_off=self._hands_off,
            # Background mode: your mouse and keyboard pause only a step that takes them over (asked first).
            hands_only_taking_over=self._background,
            app_input_takes_over=APP_INPUT_TAKES_OVER,
            foreground=self._foreground,
            pictures=pictures,
            # Guiding or a dry run acts on no app; Background mode acts on it where it is.
            show=self._show if self._mode == "act" and not self._background else None,
            acts_on_apps=self._mode == "act",
            bar=self._bar,
        )
        if self._hands_off is not None:
            self._hands_off.started()
        self._run = run
        run.asked_for = asked_for
        self._asked_for = asked_for  # the user's own words: what is said about this task is in their language
        self._authorize = authorize
        authorize.asked_for = asked_for  # the words alone: the request below may gain a preamble and hints
        said_before = self.live.held_at_start(asked_for) if self.live is not None else None  # as said, no preamble
        if said_before in ENDS_AT_START:  # cancelled by the user, or given up by voice, before it began
            await self._end_at_start(ENDS_AT_START[said_before])
            return
        if self._mode == "act" and asked_for:
            authorize.outcome = self._outcome(asked_for)
            if authorize.outcome:
                request = authorize.outcome.calculation_hint() + request
        authorize.save = save
        if save is not None:
            request = save.guidance + "\n\n" + request
        run.say("thinking")
        if self._task_model is not None and self._driver is None:
            model, brain = self._task_model
            run.say("task_model", model=model, brain=brain)  # the panel's label: which model this run asks
        if self._app_is_gone:
            return  # saying so found the app gone: no worker, no model call
        if said_before == "pause":  # the user said 停 to it before it began: it begins held ("继续" lets it go); after
            self._voice_hands().pause()  # "thinking", so the panel shows the pause (review), before the first step
        self._worker = asyncio.create_task(self._drive(agent, run, request, self._conversations[task], authorize))

    def _resumed(self) -> None:
        if self._hands_off is not None:
            self._hands_off.started()

    async def _halt(self) -> None:
        """End the current run, if any, and wait until its agent has let go.

        The agent is cancelled even when saying "stopped" fails: once the app is gone every event fails, and a run
        left going would carry on to its next model call and its next input with nobody watching."""
        await self._end_run(Run.stopped)

    async def _withdraw(self) -> None:
        """``_halt`` for a task that voice began by itself, on words that asked for none."""
        await self._end_run(Run.withdrawn)

    async def _end_at_start(self, say_ended: Callable[[Run], None]) -> None:
        await self._end_run(say_ended)
        self.live.forget()

    async def _end_run(self, say_ended: Callable[[Run], None]) -> None:
        worker, self._worker = self._worker, None
        try:
            if self._run is not None:
                self._arbiter.signal(stop())
                say_ended(self._run)
        finally:
            if worker is not None:
                worker.cancel()
                await asyncio.gather(worker, return_exceptions=True)
                if self.live is not None:  # also when the worker was cancelled before it began: nothing queued starts
                    self.live.task_ended(False)

    async def _drive(
        self, agent: AgentPort, run: Run, query: str, conversation_id: str, authorize: Authorizer
    ) -> None:
        worker = asyncio.current_task()

        def heard(kind: str, data: dict) -> None:
            self._note_own_input(kind, data)
            was_live = not run.ended
            run.heard(kind, data)
            if kind in CALL_ENDED:
                authorize.step_ended(kind, data)
            if was_live and run.ended:
                worker.cancel()

        can_watch = self._hands_off is not None or self._hands_off_factory is not None
        watcher = asyncio.create_task(self._watch(run)) if can_watch and self._mode == "act" else None
        stopped = finished = False
        result = ""  # of a task that ended by itself, for the voice to say
        try:
            summary = await agent.run(query, conversation_id, heard, authorize)
        except asyncio.CancelledError:
            stopped = True
            raise
        except Exception as error:  # noqa: BLE001 - any agent failure is reported, not raised
            log.error("Agent failed: %s", type(error).__name__)
            run.failed(error)
        else:
            ended_before = run.ended  # a failure the mapper already reported (a tool error): no answer, not finished
            if authorize.save and (reason := authorize.save.failure()):
                run.incomplete(reason)
                return
            if not run.ended and authorize.outcome and (reason := authorize.outcome.failure()):
                run.incomplete(reason)
                return
            run.done(summary)
            if not stopped and not ended_before and run.ended and self._run is run:
                self._last_request = run.asked_for  # ended by itself, with its answer
                finished, result = True, summary
        finally:
            authorize.ended(stopped)
            if watcher is not None:
                watcher.cancel()
            if self.live is not None:
                self.live.forget()  # what was said about this task is not told to a connection for the next
                self.live.task_ended(finished)  # a request said while it ran starts now, or goes
                self.live.say(SAY_RESULT, result, run.asked_for)
