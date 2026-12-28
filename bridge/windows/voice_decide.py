"""Windows live voice session bindings for the Rust intent policy."""
from dataclasses import dataclass
from itertools import chain

from .voice_numbers import _check, _query

NATIVE_WINDOWS = True
PAUSE, EXIT, RESUME, STEER, REQUEST, QUEUE, ANSWER = "pause", "exit", "resume", "steer", "request", "queue", "answer"
CANCEL_QUEUED, RELEASE, ASK_WHICH, DEFAULT, NOTHING = "cancel_queued", "release", "ask_which", "default", "nothing"
NO_CALL, NOT_GROUNDED, NO_CARD, CANNOT_RESUME, NOT_PAUSED, NO_TASK = (
    "no_call", "not_grounded", "no_card", "not_voice_paused", "not_paused", "no_task")
ECHO, QUIET, LOCAL_DIFFERS = "echo", "quiet", "local_differs"
HOLD_MAX_SYLLABLES = 4


@dataclass(frozen=True)
class State:
    running: bool = False
    voice_paused: bool = False
    other_paused: bool = False
    hands_paused: bool = False
    card: bool = False
    queued: bool = False
    echo: bool = False
    overtaken: bool = False
    quiet: bool = False
    paused_at_start: bool | None = None


@dataclass(frozen=True)
class Heard:
    kind: str | None = None
    evidence: str = ""
    transcript: str = ""
    answer: str | None = None
    needs_which: bool = False
    no_speech: bool = False
    unsent_noise: bool = False
    local: str = ""


def check_native():
    from . import voice_numbers
    if (not voice_numbers.NATIVE_WINDOWS or not grounded("2", "two") or not whole("繼續", "继续")
            or not voice_numbers.is_yes("yes") or voice_numbers.is_yes("yes ไม่")
            or not voice_numbers.is_yes("ＹＥＳ") or not whole("Straße", "STRASSE")
            or not enough_to_start("Open the calculator") or enough_to_start("stop the calculator")
            or decide(Heard("resume", "resume", "resume"), State(other_paused=True)) != (DEFAULT, CANNOT_RESUME)):
        raise OSError("Incompatible local voice policy")


def hold(text):
    return _check(1, (text,), failed=True)


def enough_to_start(text):
    """A missing or incompatible policy cannot start a task early."""
    return _check(17, (text,))


def syllables(text):
    try:
        return _query(2, (text,))
    except (ValueError, OSError, AttributeError):
        # Unknown length cannot complete a clarification or count as brief.
        return -1


def grounded(evidence, transcript):
    return _check(3, (evidence, transcript))


def whole(evidence, transcript):
    return _check(4, (evidence, transcript))


def echoes(heard, local, app_said):
    return _check(5, chain((heard, local), app_said), failed=True)


def decide(heard, state):
    # Bits are paired with decision() in intent_abi.rs. Tags are exact:
    # never case-fold an intent or an answer into an accepted value.
    fields = (state.running, state.voice_paused, state.other_paused, state.hands_paused,
              state.card, state.queued, state.echo, state.overtaken, state.quiet,
              state.paused_at_start is True, state.paused_at_start is False,
              heard.needs_which, heard.no_speech, heard.unsent_noise,
              heard.kind is not None, heard.answer is not None)
    try:
        if any(type(value) is not bool for value in fields) or (
                state.paused_at_start is not None and type(state.paused_at_start) is not bool):
            raise ValueError("Invalid voice state")
        flags = sum(1 << index for index, active in enumerate(fields) if active)
        data = (heard.kind if heard.kind is not None else "", heard.evidence,
                heard.transcript, heard.answer if heard.answer is not None else "", heard.local)
        action, reason = _query(6, data, flags, text=True).split("\0")
        return action, reason
    except (ValueError, OSError, AttributeError):
        if state.running and heard.kind in ("pause", "stop"):
            return PAUSE, ""
        return DEFAULT, NOT_GROUNDED
