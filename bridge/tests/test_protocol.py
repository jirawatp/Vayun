import json
from pathlib import Path

import pytest

from openskydive_bridge import protocol
from openskydive_bridge.redact import Redactor

FIXTURES = [
    json.loads(line)
    for line in (Path(__file__).parents[2] / "protocol" / "fixtures.jsonl").read_text(encoding="utf-8").splitlines()
    if line.strip()
]
COMMANDS = [f for f in FIXTURES if f["dir"] == "command"]
EVENTS = [f for f in FIXTURES if f["dir"] == "event"]


@pytest.mark.parametrize("fixture", COMMANDS, ids=lambda f: f["type"])
def test_parses_every_command_fixture(fixture):
    command = protocol.parse_command(json.dumps(fixture))
    assert command is not None
    assert command.type == fixture["type"]


@pytest.mark.parametrize("fixture", EVENTS, ids=lambda f: f["type"])
def test_encodes_every_event_fixture_unchanged(fixture):
    fields = {k: v for k, v in fixture.items() if k not in ("dir", "type")}
    event = protocol.Event(fixture["type"], fields)
    assert json.loads(protocol.encode_event(event, Redactor(()).scrub)) == fixture


def test_encoded_event_keeps_text_in_other_languages_as_written():
    event = protocol.Event("done", {"task": "t1", "summary": "Gespeichert unter Downloads → Café", "steps": 1})
    assert "Downloads → Café" in protocol.encode_event(event, Redactor(()).scrub)


def test_encoded_event_is_a_single_line():
    event = protocol.Event("failed", {"task": "t1", "reason": "line one\nline two", "detail": ""})
    assert "\n" not in protocol.encode_event(event, Redactor(()).scrub)


@pytest.mark.parametrize(
    "line",
    ["", "not json", "[]", '{"dir":"command","type":"teleport"}', '{"dir":"event","type":"done","task":"t1"}'],
)
def test_rejects_lines_that_are_not_known_commands(line):
    assert protocol.parse_command(line) is None


def test_start_requires_text_and_a_known_mode():
    assert protocol.parse_command('{"dir":"command","type":"start","task":"t1","mode":"act"}') is None
    assert protocol.parse_command('{"dir":"command","type":"start","task":"t1","text":"x","mode":"fly"}') is None


def test_input_settings_require_a_complete_snapshot_of_booleans_only():
    snapshot = next(item for item in COMMANDS if item["type"] == "input_settings")
    for key in ("confirm_all", "confirm_risky", "pause_on_input"):
        assert protocol.parse_command(json.dumps({k: v for k, v in snapshot.items() if k != key})) is None
        for invalid in (0, 1, "false", None, []):
            assert protocol.parse_command(json.dumps({**snapshot, key: invalid})) is None
    assert protocol.parse_command(json.dumps({**snapshot, "mode": "act"})) is None


def test_start_carries_its_fields():
    command = protocol.parse_command('{"dir":"command","type":"start","task":"t1","text":"Export","mode":"dry"}')
    assert (command.task, command.text, command.mode) == ("t1", "Export", "dry")


def test_a_plan_step_can_only_add_a_boolean_risk_mark():
    step = next(item for item in COMMANDS if item["type"] == "step" and "risky" in item)
    assert protocol.parse_command(json.dumps(step)).risky is True
    for invalid in (0, 1, "false", None, []):
        assert protocol.parse_command(json.dumps({**step, "risky": invalid})) is None


@pytest.mark.parametrize("kind", ["start", "drive", "set_mode"])
def test_background_is_a_boolean_on_the_commands_that_carry_a_mode(kind):
    command = dict(dir="command", type=kind, task="t1", text="x", mode="act")
    assert protocol.parse_command(json.dumps({**command, "background": True})).fields["background"] is True
    assert protocol.parse_command(json.dumps({**command, "background": "yes"})) is None


@pytest.mark.parametrize("consent", [1, "true", None, []])
def test_continuous_voice_consent_must_be_boolean(consent):
    command = dict(dir="command", type="set_live_voice", on=True, voice_provider="gpt-live", voice_continuous=consent)
    assert protocol.parse_command(json.dumps(command)) is None


def test_voice_off_says_why_in_one_of_the_known_words():
    line = '{"dir":"command","type":"set_live_voice","on":false,"why":"%s"}'
    assert protocol.parse_command(line % "overlay_closed").fields["why"] == "overlay_closed"
    assert protocol.parse_command(line % "because I said so") is None


REFUSED = dict(dir="command", type="voice_refused", task="t1")


@pytest.mark.parametrize("why", ["look", "busy", "gone", "off"])
def test_a_refused_answer_names_its_question_and_why(why):
    command = protocol.parse_command(json.dumps({**REFUSED, "what": "answer", "id": "c1", "why": why}))
    assert (command.task, command.what, command.id, command.why) == ("t1", "answer", "c1", why)


@pytest.mark.parametrize("why", ["busy", "gone", "off"])
def test_a_refused_change_has_no_question(why):
    command = protocol.parse_command(json.dumps({**REFUSED, "what": "steer", "why": why}))
    assert (command.what, command.why) == ("steer", why) and "id" not in command.fields


@pytest.mark.parametrize("fields", [
    {"what": "answer", "why": "look"},
    {"what": "answer", "id": 1, "why": "look"},
    {"what": "answer", "id": "c1"},
    {"what": "answer", "id": "c1", "why": "switch"},
    {"what": "answer", "id": "c1", "why": ["look"]},
    {"what": "steer", "why": "look"},
    {"what": "steer", "id": "c1", "why": "busy"},
    {"what": "start", "why": "busy"},
    {"why": "busy"},
])
def test_a_refusal_outside_its_words_is_no_command(fields):
    assert protocol.parse_command(json.dumps({**REFUSED, **fields})) is None


def test_the_words_of_a_refusal_do_not_turn_voice_off():
    for why in ("look", "busy", "gone", "off"):
        line = json.dumps(dict(dir="command", type="set_live_voice", on=False, why=why))
        assert protocol.parse_command(line) is None


def test_a_follow_up_may_name_the_stopped_task_it_goes_on_from():
    line = {"dir": "command", "type": "follow_up", "task": "t2", "text": "Now?", "previous_task": "t1"}
    assert protocol.parse_command(json.dumps(line)).previous_task == "t1"
    assert protocol.parse_command(json.dumps({**line, "previous_task": 1})) is None
