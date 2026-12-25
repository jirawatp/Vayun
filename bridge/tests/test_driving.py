"""A task another agent drives: each step it sends goes through the same checks and overlay as the app's own agent."""

import asyncio
import json

from openskydive_bridge.driver import Driving
from openskydive_bridge.protocol import Event, StepAnswer, encode_reply, parse_command
from openskydive_bridge.redact import Redactor
from openskydive_bridge.scope import EveryApp, OneApp
from openskydive_bridge.session import Session

READ = ("Looking at Mail", "computer.app('Mail').read()")
READ_NUMBERS = ("Looking at Numbers", "computer.app('Numbers').read()")
FULL_NUMBERS = (READ_NUMBERS[0], "computer.app('Numbers').read(full=True)")
CLICK = ("Click Export", "computer.app('Numbers').element(7).click()")
SEND = ("Send the reply", "computer.app('Mail').element(5).click()")
POINTED = ("Click Export, top right", "computer.point((120, 40)).click()")


def command(kind, **fields):
    parsed = parse_command(json.dumps({"dir": "command", "type": kind, **fields}))
    assert parsed is not None
    return parsed


def event(kind, **fields):
    return Event(kind, {"task": "t1", **fields})


class Desk:
    """The desktop as the test wants it: records each call and answers with a picture of what it ran."""

    def __init__(self, fail_with=None, is_error=False, slow=0.0):
        self.calls = []
        self.turns = 0
        self._fail_with = fail_with
        self._is_error = is_error
        self._slow = slow

    def turn(self):
        desk = self

        class Turn:
            async def __aenter__(self):
                desk.turns += 1

            async def __aexit__(self, *exc):
                return False

        return Turn()

    async def call(self, title, code):
        self.calls.append((title, code))
        await asyncio.sleep(self._slow)
        if self._fail_with is not None:
            raise self._fail_with
        return {"content": [{"type": "text", "text": f"ran {code}"}], "isError": self._is_error}

    async def close(self):
        pass


class NoModel:
    """The app's own agent, which a driven task must never call."""

    called = False

    async def run(self, query, conversation_id, on_event, authorize):
        NoModel.called = True
        return "the model ran"

    async def close(self):
        pass


class Driven:
    """Stands where the app does for a driven task: sends its commands, collects events and step answers."""

    def __init__(self, desk=None, confirm=True, confirm_all=False, scope=EveryApp()):
        self.desk = desk or Desk()
        self.events = []
        self.answers = []
        self.session = Session(
            NoModel(),
            self.events.append,
            scope=scope,
            confirm=confirm,
            confirm_all=confirm_all,
            keys_timeout=1.0,
            driving=Driving(self.desk, self.answers.append),
        )

    async def send(self, kind, **fields):
        await self.session.handle(command(kind, **fields))

    async def begin(self, mode="act"):
        await self.send("drive", task="t1", text="Export the report and mail it to Dana", mode=mode)

    async def step(self, step, number=1, task="t1"):
        title, code = step
        await self.send("step", task=task, id=f"s{number}", title=title, code=code)

    def answer(self, number):
        return next((a for a in self.answers if a.id == f"s{number}"), None)

    def of(self, kind):
        return [e for e in self.events if e.type == kind]

    async def until(self, check):
        async with asyncio.timeout(2):
            while not check():
                await asyncio.sleep(0.001)

    async def answered(self, number):
        await self.until(lambda: self.answer(number) is not None)
        return self.answer(number)


async def test_a_driven_step_runs_on_the_desktop_and_shows_in_the_overlay():
    driven = Driven()
    await driven.begin()
    await driven.step(READ)
    answer = await driven.answered(1)
    assert answer.outcome == "ran" and not answer.is_error
    assert answer.content == ({"type": "text", "text": "ran computer.app('Mail').read()"},)
    assert driven.desk.calls == [READ]
    assert driven.events == [
        event("thinking"),
        event("step", n=1, title="Looking at Mail", dry=False),
        event("thinking"),
    ]


async def test_finish_ends_the_task_with_the_drivers_summary_and_no_model_runs():
    NoModel.called = False
    driven = Driven()
    await driven.begin()
    await driven.step(READ)
    await driven.answered(1)
    await driven.send("finish", task="t1", summary="Mailed the report to Dana")
    await driven.until(lambda: driven.of("done"))
    assert driven.of("done") == [event("done", summary="Mailed the report to Dana", steps=1)]
    assert not NoModel.called


async def test_the_steps_of_one_task_share_one_desktop_turn():
    driven = Driven()
    await driven.begin()
    await driven.step(READ, 1)
    await driven.step(CLICK, 2)
    await driven.answered(2)
    assert driven.desk.turns == 1 and len(driven.desk.calls) == 2


async def test_in_a_dry_run_a_click_is_planned_and_not_run():
    driven = Driven()
    await driven.begin(mode="dry")
    await driven.step(CLICK)
    answer = await driven.answered(1)
    assert answer.outcome == "not_run" and "dry run" in answer.note
    assert driven.desk.calls == []
    assert event("step", n=1, title="Click Export", dry=True) in driven.events


async def test_when_guiding_a_click_is_circled_for_the_user_to_do():
    driven = Driven()
    await driven.begin(mode="guide")
    await driven.step(POINTED)
    answer = await driven.answered(1)
    assert answer.outcome == "not_run" and "user" in answer.note
    assert driven.desk.calls == []
    assert [e.fields["title"] for e in driven.of("guide")] == ["Click Export, top right"]


async def test_a_risky_step_waits_for_the_user_and_runs_when_allowed():
    driven = Driven()
    await driven.begin()
    await driven.step(SEND)
    await driven.until(lambda: driven.of("confirm"))
    assert driven.answer(1) is None and driven.desk.calls == []
    await driven.send("answer", task="t1", id=driven.of("confirm")[0].fields["id"], allow=True)
    assert (await driven.answered(1)).outcome == "ran"
    assert driven.desk.calls == [SEND]


async def test_a_risky_step_the_user_skips_is_not_run_and_says_so():
    driven = Driven()
    await driven.begin()
    await driven.step(SEND)
    await driven.until(lambda: driven.of("confirm"))
    await driven.send("answer", task="t1", id=driven.of("confirm")[0].fields["id"], allow=False)
    answer = await driven.answered(1)
    assert answer.outcome == "not_run" and "Skip" in answer.note
    assert driven.desk.calls == []


async def test_a_plan_risk_mark_asks_for_the_exact_step_even_with_a_neutral_title_and_code():
    driven = Driven(confirm=True, confirm_all=False)
    try:
        await driven.begin()
        await driven.send("step", task="t1", id="s1", title=CLICK[0], code=CLICK[1], risky=True)
        await driven.until(lambda: driven.of("confirm") or driven.answer(1))
        assert not driven.desk.calls and driven.answer(1) is None
        first = driven.of("confirm")[0].fields
        assert first["step_id"] == "s1"
        await driven.send("answer", task="t1", id=first["id"], allow=False)
        assert (await driven.answered(1)).outcome == "not_run"
        assert not driven.desk.calls
        await driven.send("step", task="t1", id="s2", title=CLICK[0], code=CLICK[1], risky=False)
        assert (await driven.answered(2)).outcome == "ran"
        assert driven.desk.calls == [CLICK]
    finally:
        await driven.session.close()


async def test_a_plan_cannot_downgrade_a_risky_title_or_bypass_a_pause_or_private_mode():
    driven = Driven(scope=OneApp("Mail"))
    try:
        await driven.begin()
        await driven.send("step", task="t1", id="s1", title=SEND[0], code=SEND[1], risky=False)
        await driven.until(lambda: driven.of("confirm"))
        await driven.send("answer", task="t1", id=driven.of("confirm")[0].fields["id"], allow=False)
        assert (await driven.answered(1)).outcome == "not_run"
        await driven.send("step", task="t1", id="s2", title=CLICK[0], code=CLICK[1], risky=True)
        assert 'Private mode shares only "Mail"' in (await driven.answered(2)).note
        await driven.send("pause", task="t1")
        await driven.send("step", task="t1", id="s3", title=SEND[0], code=SEND[1], risky=True)
        answer = await driven.answered(3)
        assert answer.outcome == "not_run" and "Paused" in answer.note
        assert not driven.desk.calls and len(driven.of("confirm")) == 1
    finally:
        await driven.session.close()


async def test_questions_belong_to_the_executing_step_and_only_its_task_can_answer():
    driven = Driven(confirm_all=True)
    try:
        await driven.begin()
        await driven.step(SEND, 1)
        await driven.step(CLICK, 2)
        await driven.until(lambda: driven.of("confirm"))
        first = driven.of("confirm")[0].fields
        assert first["step_id"] == "s1"
        await driven.send("answer", task="other", id=first["id"], allow=True)
        await driven.send("answer", task="t1", id=first["id"], allow=False)
        assert (await driven.answered(1)).outcome == "not_run"
        await driven.until(lambda: len(driven.of("confirm")) == 2)
        second = driven.of("confirm")[1].fields
        assert second["step_id"] == "s2"
        await driven.send("answer", task="t1", id=first["id"], allow=True)
        await driven.send("answer", task="t1", id=second["id"], allow=False)
        assert (await driven.answered(2)).outcome == "not_run"
        assert not driven.desk.calls
    finally:
        await driven.session.close()


async def test_stopping_answers_the_waiting_step_as_stopped():
    driven = Driven()
    await driven.begin()
    await driven.step(SEND, 1)
    await driven.step(READ, 2)
    await driven.until(lambda: driven.of("confirm"))
    await driven.send("stop", task="t1")
    assert (await driven.answered(1)).outcome == "stopped"
    assert (await driven.answered(2)).outcome == "stopped"
    assert driven.of("stopped") == [event("stopped")]
    assert driven.desk.calls == []


async def test_a_step_waits_while_the_user_has_paused_the_task():
    driven = Driven()
    await driven.begin()
    await driven.send("pause", task="t1")
    await driven.step(READ)
    await asyncio.sleep(0.03)
    assert driven.answer(1) is None and driven.desk.calls == []
    await driven.send("resume", task="t1")
    assert (await driven.answered(1)).outcome == "ran"


async def test_input_settings_apply_to_the_next_step_of_the_same_drive_turn():
    driven = Driven(confirm_all=True)
    await driven.begin()
    try:
        await driven.step(CLICK)
        await driven.until(lambda: driven.of("confirm"))
        question = driven.of("confirm")[0]
        await driven.send("input_settings", confirm_all=False, confirm_risky=True, pause_on_input=False)
        await asyncio.sleep(0)
        assert driven.of("confirm") == [question] and driven.answer(1) is None and not driven.desk.calls
        await driven.send("answer", task="t1", id=question.fields["id"], allow=False)
        assert (await driven.answered(1)).outcome == "not_run"
        await driven.step(CLICK, 2)
        assert (await driven.answered(2)).outcome == "ran"
        await driven.step(SEND, 3)
        await driven.until(lambda: len(driven.of("confirm")) == 2)
        await driven.send("answer", task="t1", id=driven.of("confirm")[-1].fields["id"], allow=False)
        assert (await driven.answered(3)).outcome == "not_run"
        await driven.send("input_settings", confirm_all=True, confirm_risky=True, pause_on_input=False)
        await driven.step(CLICK, 4)
        await driven.until(lambda: len(driven.of("confirm")) == 3)
        assert driven.answer(4) is None and driven.desk.calls == [CLICK] and driven.desk.turns == 1
    finally:
        await driven.send("stop", task="t1")


async def test_changing_input_settings_during_a_pause_never_resumes_or_changes_scope():
    driven = Driven(confirm_all=True, scope=OneApp("Mail"))
    await driven.begin()
    try:
        await driven.send("pause", task="t1")
        await driven.step(READ)
        await driven.send("input_settings", confirm_all=False, confirm_risky=False, pause_on_input=False)
        await asyncio.sleep(0.02)
        assert not driven.of("resumed") and not driven.answers and not driven.desk.calls
        await driven.send("resume", task="t1")
        assert (await driven.answered(1)).outcome == "ran"
        await driven.step(CLICK, 2)
        assert "Private mode" in (await driven.answered(2)).note
        assert driven.desk.calls == [READ] and driven.desk.turns == 1
    finally:
        await driven.send("stop", task="t1")


async def test_changing_confirmation_switches_does_not_turn_a_dry_run_into_input():
    driven = Driven(confirm_all=True)
    await driven.begin(mode="dry")
    try:
        await driven.send("input_settings", confirm_all=False, confirm_risky=False, pause_on_input=False)
        await driven.step(CLICK)
        assert (await driven.answered(1)).outcome == "not_run"
        assert not driven.desk.calls
    finally:
        await driven.send("stop", task="t1")


async def test_a_step_for_a_task_that_is_not_being_driven_is_refused():
    driven = Driven()
    await driven.step(READ)
    assert (await driven.answered(1)).outcome == "no_task"
    await driven.begin()
    await driven.step(READ, 2, task="other")
    assert (await driven.answered(2)).outcome == "no_task"
    assert driven.desk.calls == []


async def test_a_step_after_finish_is_refused():
    driven = Driven()
    await driven.begin()
    await driven.send("finish", task="t1", summary="Done")
    await driven.until(lambda: driven.of("done"))
    await driven.step(READ)
    assert (await driven.answered(1)).outcome == "no_task"


async def test_an_error_inside_the_code_is_returned_and_the_task_goes_on():
    driven = Driven(Desk(is_error=True))
    await driven.begin()
    await driven.step(READ)
    answer = await driven.answered(1)
    assert answer.outcome == "ran" and answer.is_error
    assert not driven.of("failed")


async def test_a_desktop_that_breaks_fails_the_task_and_the_step():
    driven = Driven(Desk(fail_with=RuntimeError("helper crashed")))
    await driven.begin()
    await driven.step(CLICK)
    assert (await driven.answered(1)).outcome == "failed"
    await driven.until(lambda: driven.of("failed"))
    assert driven.of("failed")[0].fields["detail"] == "something may have changed; check the app"


async def test_starting_a_new_task_stops_the_driven_one():
    driven = Driven(Desk(slow=30))
    await driven.begin()
    await driven.step(READ)
    await driven.until(lambda: driven.desk.calls)
    await driven.send("start", task="t2", text="Something else", mode="act")
    assert (await driven.answered(1)).outcome == "stopped"


def test_a_step_answer_is_a_reply_line_the_overlay_does_not_take_for_an_event():
    line = json.loads(encode_reply(StepAnswer("s1", "not_run", note="Shown only"), Redactor(()).scrub))
    assert line == {
        "dir": "reply", "type": "step_result", "id": "s1", "outcome": "not_run",
        "content": [], "is_error": False, "note": "Shown only",
    }


def test_drive_step_and_finish_commands_are_checked():
    assert parse_command(json.dumps({"dir": "command", "type": "drive", "task": "t", "text": "x", "mode": "fly"})) is None
    assert parse_command(json.dumps({"dir": "command", "type": "step", "task": "t", "id": "s1", "title": "x"})) is None
    assert parse_command(json.dumps({"dir": "command", "type": "finish", "task": "t"})) is None
    assert parse_command(json.dumps({"dir": "command", "type": "finish", "task": "t", "summary": "ok"})) is not None


async def test_a_bridge_that_cannot_be_driven_fails_the_task_at_once():
    events = []
    session = Session(NoModel(), events.append, scope=EveryApp())
    await session.handle(command("drive", task="t1", text="Mail it", mode="act"))
    assert [e.type for e in events] == ["failed"] and events[0].fields["detail"] == "nothing changed"
    await session.handle(command("step", task="t1", id="s1", title="Look", code="computer.read()"))


async def test_a_desktop_failure_without_words_is_named_by_its_kind():
    driven = Driven(Desk(fail_with=TimeoutError()))
    await driven.begin()
    await driven.step(CLICK)
    await driven.until(lambda: driven.of("failed"))
    assert driven.of("failed")[0].fields["reason"] == "TimeoutError"


async def test_in_private_mode_a_driven_step_outside_the_shared_app_never_reaches_the_desktop():
    driven = Driven(scope=OneApp("Mail"))
    await driven.begin()
    await driven.step(("Look at the screen", "computer.read()"), 1)
    await driven.step(CLICK, 2)
    await driven.step(READ, 3)
    refused = [await driven.answered(1), await driven.answered(2)]
    assert [a.outcome for a in refused] == ["not_run", "not_run"]
    assert all('Private mode shares only "Mail"' in a.note for a in refused)
    assert (await driven.answered(3)).outcome == "ran"
    assert driven.desk.calls == [READ]


async def test_in_private_mode_a_guide_step_outside_the_shared_app_is_still_shown_to_the_user():
    driven = Driven(scope=OneApp("Mail"))
    await driven.begin(mode="guide")
    await driven.step(POINTED)
    answer = await driven.answered(1)
    assert answer.outcome == "not_run" and "being guided" in answer.note
    assert [e.fields["title"] for e in driven.of("guide")] == ["Click Export, top right"]
