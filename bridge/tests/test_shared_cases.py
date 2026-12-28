"""The safety rules as tables that Rust reads too (qa/windows-runtime/*-cases.json).

The Python code is the reference while it exists: a rule that changes here must change its table, and Rust then
fails until it follows. Each file says in its first field how to read it."""

import json
from pathlib import Path
from unittest.mock import MagicMock

import pytest

from openskydive_bridge import arbiter, gate, hands_off, plan_steps
from openskydive_bridge.arbiter import Arbiter
from openskydive_bridge.gate import Gate, OutOfScope, needs_confirmation
from openskydive_bridge.hands_off import HandsOff
from openskydive_bridge.plan_runner import PlanRun, _Stop
from openskydive_bridge.redact import Redactor, scrub_tree
from openskydive_bridge.scope import EveryApp, OneApp
from openskydive_bridge.session import Session
from openskydive_bridge.task_policy import TaskPolicy

FOLDER = Path(__file__).parents[2] / "qa" / "windows-runtime"


def shared(name: str) -> dict:
    return json.loads((FOLDER / f"{name}-cases.json").read_text(encoding="utf-8"))


def named(cases: list[dict]):
    assert len({case["name"] for case in cases}) == len(cases)
    return pytest.mark.parametrize("case", cases, ids=lambda case: case["name"])


# --- redact.py ------------------------------------------------------------------------------------------------------

REDACT = shared("redact")


def redactor(monkeypatch) -> Redactor:
    names = tuple(f"MADE_UP_{n}" for n in range(len(REDACT["secrets"])))
    monkeypatch.setattr("openskydive_bridge.redact.KEY_VARIABLES", names)
    return Redactor.from_env(dict(zip(names, REDACT["secrets"])))


def test_text_is_scrubbed_as_in_the_table(monkeypatch):
    scrub = redactor(monkeypatch).scrub
    assert [[text, scrub(text)] for text, _ in REDACT["text"]] == REDACT["text"]


def test_a_message_is_scrubbed_as_in_the_table(monkeypatch):
    scrub = redactor(monkeypatch).scrub
    assert [[message, scrub_tree(message, scrub)] for message, _ in REDACT["tree"]] == REDACT["tree"]


# --- arbiter.py -----------------------------------------------------------------------------------------------------

HOLD = shared("hold")
SIGNALS = {
    "pause_button": arbiter.pause_button("Paused"),
    "resume_button": arbiter.resume_button(),
    "user_input": arbiter.user_input("moved"),
    "speaking": arbiter.voice_soft_hold(),
    "voice_pause": arbiter.voice_pause(),
    "voice_resume": arbiter.voice_resume(),
    "voice_resume_after_hands": arbiter.voice_resume_after_hands(),
    "stop": arbiter.stop(),
    "instruction": arbiter.new_instruction("Use 9"),
}
# The holder's name in the table for each source in the code.
HOLDERS = {arbiter.VOICE_SOFT: "speaking", arbiter.VOICE: "voice_pause"}


def test_each_signal_is_as_strong_as_in_the_table():
    assert {name: signal.priority for name, signal in SIGNALS.items()} == HOLD["priorities"]


@named(HOLD["cases"])
def test_a_hold_goes_as_in_the_table(case):
    said, graces = [], []
    state = {"question": False, "running": True}
    held = Arbiter(confirming=lambda: state["question"])

    def begin():
        state.update(question=False, running=True)
        held.begin(lambda kind, **fields: said.append(kind), on_resume=lambda: graces.append(1), steer=lambda text: True)

    begin()
    for number, (do, *expected) in enumerate(case["steps"], 1):
        said.clear()
        graces.clear()
        changed, before = None, held.holder
        match do:
            case "begin":
                begin()
            case "ended":
                state["running"] = False
            case "question" | "answered":
                state["question"] = do == "question"
            case "speech_over":
                changed = held.let_go_of_speaking()
            case _:
                changed = held.signal(SIGNALS[do], running=state["running"])
        assert len(said) <= 1 and len(graces) <= 1
        # The arbiter alone would let it clear the button's pause. No case may teach that.
        assert do != "voice_resume_after_hands" or not changed or before == "user_input"
        holder = HOLDERS.get(held.holder, held.holder)
        seen = [changed, holder, held.free, held._held.is_set(), held.epoch, said[0] if said else None, bool(graces)]
        assert seen == expected, (number, do)


@pytest.mark.parametrize("holder, changed, grace", HOLD["spoken_resume"])
def test_a_spoken_resume_goes_as_in_the_table(holder, changed, grace):
    now = 100.0
    hands = HandsOff(lambda: 0.0, lambda: now)  # input at this moment
    held = Arbiter()
    held.begin(lambda kind, **fields: None, on_resume=hands.started)
    if holder is not None:
        assert held.signal(SIGNALS[holder])
    session = MagicMock(_arbiter=held, _hands_off=hands)
    assert Session._voice_hands(session).resume() is changed
    assert HOLDERS.get(held.holder, held.holder) == (None if changed else holder)
    now += 0.25  # soon after it, where a grace would still take input for the resume's own
    assert hands.user_active() is not grace


# --- hands_off.py ---------------------------------------------------------------------------------------------------

HANDS = shared("hands-off")


def test_the_limits_are_those_of_the_table():
    assert HANDS["seconds"] == {"active_within": hands_off.ACTIVE_WITHIN, "grace": hands_off.GRACE,
                                "chain": hands_off.CHAIN, "own_slack": hands_off.OWN_SLACK}


@named(HANDS["cases"])
def test_the_persons_input_is_told_as_in_the_table(case):
    now, last_input = case["timeline"][0][0], None
    hands = HandsOff(lambda: None if last_input is None else now - last_input, lambda: now)
    for at, what, *expected in case["timeline"]:
        assert at >= now
        now = at
        match what:
            case "input":
                last_input = now
            case "silent":
                last_input = None
            case "start" | "resume" | "answer":
                hands.started()
            case "spoken_resume":
                hands.resumed_by_voice()
            case "look":
                hands.observe()
            case "step":
                hands.acting()
            case "step_over":
                hands.acted()
            case "active":
                assert [hands.user_active()] == expected, at
            case _:
                raise AssertionError(what)


# --- gate.py, plan_steps.py and plan_runner.py ----------------------------------------------------------------------

GATE = shared("gate")


@pytest.mark.parametrize("case", GATE["check"], ids=lambda case: json.dumps(case, ensure_ascii=False))
def test_the_gate_decides_as_in_the_table(case, monkeypatch):
    case = dict(case)
    background = case.pop("background", False)
    monkeypatch.setattr(gate, "background_input", lambda: background)
    decision = case.pop("decision")
    if "policy" in case:
        scope = TaskPolicy.parse(json.dumps({"app": case.pop("policy"), "actions": ["tree"],
                                             "model_origin": "http://127.0.0.1:11434"}))
    else:
        scope = OneApp(case.pop("scope")) if "scope" in case else EveryApp()
    rule = Gate(case.pop("mode", "act"), scope, confirm=case.pop("confirm", True),
                confirm_all=case.pop("confirm_all", False))
    title, code = case.pop("title", "Look"), case.pop("code", "app.read()")
    given = rule.check(title, code, case.pop("takes_over", False), **case)
    assert ("out_of_scope" if isinstance(given, OutOfScope) else given.name.lower()) == decision


def test_a_step_needs_confirmation_as_in_the_table():
    rows = GATE["needs_confirmation"]
    assert [[*row[:3], needs_confirmation(row[0], row[1], label=row[2])] for row in rows] == rows


def test_a_chord_is_asked_about_as_in_the_table():
    assert [[chord, plan_steps.risky_chord(chord) is not None] for chord, _ in GATE["chords"]] == GATE["chords"]


class Refusing:
    """A desktop that runs nothing."""

    async def act(self, title, code, *, risky=False):
        return "refused"


@named(GATE["plan"])
async def test_a_plan_asks_for_the_reason_in_the_table(case):
    shown = GATE["trees"][case["tree"]]
    words = dict(map(tuple, shown))
    tree = 'App: "X".\nWindow 0: "Page" (main, current); window=0\n'
    if case["focus"] is not None:
        tree += f"Reported AX focus in window 0 at capture: element {case['focus']}.\n"
    tree += "Tree: full\n" + "".join(f"\t{number} {label}\n" for number, label in shown)

    def read(step: dict) -> plan_steps.Step:
        data = {"title": "Go on", "expect": {"kind": "none"}, **step}
        if "element" in step:
            data["label"] = words[step["element"]]
        if step["kind"] == "scroll":
            data["direction"] = "down"
        if step["kind"] == "wait":
            data["seconds"] = 0.1
        parsed = plan_steps.read_plan({"app": "X", "steps": [data]}, tree)
        assert not parsed.cut
        return parsed.steps[0]

    # The runner's own state before the step, without the reads and the checks that led to it.
    runner = PlanRun(Refusing())
    ran = [read(step) for step in case["ran"]]
    runner._tree, runner._ran, runner._since = tree, ran, ran[case["read"]:]
    runner._dialog = "a dialog opened" if case.get("dialog") else None
    runner._screen_changed = case.get("screen_changed", False)
    runner._shown = "shown"  # the step is judged, then only shown
    records: list[dict] = []
    with pytest.raises(_Stop):
        await runner._step("X", read(case["step"]), records)
    why = records[0].get("risky")
    if case["risk"] is None:
        assert why is None
    else:
        assert why is not None and why.startswith(GATE["reasons"][case["risk"]])
