"""End-to-end Drive decisions on a scripted desktop. No live screen or model."""

import pytest

from openskydive_bridge import driver

from .test_driving import Desk, Driven

READ = ("Read Notes", "computer.app('Notes').read()")
FULL = ("Read Notes", "computer.app('Notes').read(full=True)")
CLICK = ("Select note", "computer.app('Notes').element(4).click()")
TYPE = ("Write draft", "computer.app('Notes').element(7).type_text('สวัสดี')")
MOVE = ("Move during drag", "g.move_to((65, 40))")
CHECK = "Please verify you are human. CAPTCHA"


class Page(Desk):
    def __init__(self, text="Ready"):
        super().__init__()
        self.text = text
        self.error = False

    async def call(self, title, code):
        self.calls.append((title, code))
        content = [] if self.text is None else [{"type": "text", "text": self.text}]
        return {"content": content, "isError": self.error}


@pytest.mark.parametrize("action", [CLICK, TYPE])
async def test_duplicate_input_does_not_run_until_observed(action):
    drive = Driven(Page())
    await drive.begin()
    try:
        await drive.step(action)
        assert (await drive.answered(1)).outcome == "ran"
        await drive.step(("New title", action[1]), 2)
        assert (await drive.answered(2)).outcome == "not_run"
        assert drive.desk.calls == [action]
        await drive.step(READ, 3)
        assert (await drive.answered(3)).outcome == "ran"
        await drive.step(action, 4)
        assert (await drive.answered(4)).outcome == "ran"
        assert drive.desk.calls == [action, READ, action]
    finally:
        await drive.session.close()


@pytest.mark.parametrize("banner", [CHECK, "HTTP 429 Too Many Requests. Retry later.", "ยืนยันว่าคุณเป็นมนุษย์"])
async def test_notice_pauses_the_same_task_and_old_or_premature_commands_never_run(banner):
    drive = Driven(Page(banner))
    await drive.begin()
    try:
        await drive.step(READ)
        await drive.step(CLICK, 2)
        answer = await drive.answered(1)
        assert drive.of("paused") and answer.outcome == "ran" and answer.note
        assert banner not in answer.note and banner not in drive.of("paused")[0].fields["reason"]
        assert (await drive.answered(2)).outcome == "not_run"
        for i, step in enumerate((MOVE, CLICK, TYPE, READ), 3):
            await drive.step(step, i)
            assert (await drive.answered(i)).outcome == "not_run"
        assert drive.desk.calls == [READ] and not drive.of("confirm")
        await drive.send("resume", task="t1")
        await drive.step(TYPE, 7)
        assert (await drive.answered(7)).outcome == "not_run"
        drive.desk.text = "Ready"
        await drive.step(READ, 8)
        assert (await drive.answered(8)).outcome == "ran"
        await drive.step(TYPE, 9)
        assert (await drive.answered(9)).outcome == "ran"
        assert drive.desk.calls == [READ, FULL, TYPE] and drive.desk.turns == 1
    finally:
        await drive.session.close()


async def test_wait_time_requires_an_explicit_resume_then_a_fresh_read_of_the_original_app(monkeypatch):
    now = 20.0
    monkeypatch.setattr(driver, "monotonic", lambda: now)
    drive = Driven(Page("HTTP 429 Too Many Requests\nRetry-After: 30"))
    await drive.begin()
    try:
        await drive.step(READ)
        assert "30 seconds" in (await drive.answered(1)).note
        now += 29.5
        await drive.send("resume", task="t1")
        assert not drive.of("resumed") and "1 second" in drive.of("paused")[-1].fields["reason"]
        now += 0.5
        await drive.send("resume", task="old")
        await drive.step(CLICK, 2)
        assert (await drive.answered(2)).outcome == "not_run" and not drive.of("resumed")
        await drive.send("resume", task="t1")
        assert len(drive.of("resumed")) == 1
        drive.desk.text = "Ready"
        await drive.step(("Other app", "computer.app('Mail').read()"), 3)
        assert (await drive.answered(3)).outcome == "not_run"
        assert drive.desk.calls == [READ]
        for index, (text, error) in enumerate([(None, False), ("  ", False), ("Failed", True)], 4):
            drive.desk.text, drive.desk.error = text, error
            await drive.step(READ, index)
            await drive.answered(index)
            await drive.step(TYPE, index + 10)
            assert (await drive.answered(index + 10)).outcome == "not_run"
        drive.desk.error, drive.desk.text = False, "Ready"
        await drive.step(READ, 7)
        await drive.answered(7)
        await drive.step(CLICK, 8)
        assert (await drive.answered(8)).outcome == "ran"
        assert drive.desk.calls == [READ] + [FULL] * 4 + [CLICK]
    finally:
        await drive.session.close()


async def test_persistent_verification_repauses_without_auto_retry_and_stop_releases_the_task():
    drive = Driven(Page(CHECK))
    await drive.begin()
    try:
        for n in (1, 2):
            await drive.step(READ, n)
            assert "Verification" in (await drive.answered(n)).note
            assert len(drive.of("paused")) == n
            if n == 1:
                await drive.send("resume", task="t1")
        await drive.send("stop", task="t1")
        assert drive.of("stopped") and drive.desk.calls == [READ, FULL]
    finally:
        await drive.session.close()


async def test_failed_edit_blocks_even_a_different_input_and_a_read_error_cannot_clear_it():
    drive = Driven(Page())
    await drive.begin()
    try:
        drive.desk.error = True
        await drive.step(TYPE)
        assert (await drive.answered(1)).is_error
        await drive.step(READ, 2)
        assert (await drive.answered(2)).is_error
        await drive.step(CLICK, 3)
        assert (await drive.answered(3)).outcome == "not_run"
        drive.desk.error = False
        await drive.step(READ, 4)
        await drive.answered(4)
        await drive.step(CLICK, 5)
        assert (await drive.answered(5)).outcome == "ran"
        assert drive.desk.calls == [TYPE, FULL, FULL, CLICK]
    finally:
        await drive.session.close()


async def test_movement_and_focus_changes_require_observation_before_using_stale_targets():
    drive = Driven(Page(), confirm=False)
    await drive.begin()
    try:
        await drive.step(MOVE)
        assert (await drive.answered(1)).outcome == "ran"
        await drive.step(CLICK, 2)
        assert "observe" in (await drive.answered(2)).note.lower()
        await drive.step(READ, 3)
        await drive.answered(3)
        await drive.step(CLICK, 4)
        assert (await drive.answered(4)).outcome == "ran"
        await drive.step(("Write to focus", "computer.type_text('example')"), 5)
        assert "observe" in (await drive.answered(5)).note.lower()
        assert drive.desk.calls == [MOVE, READ, CLICK]
    finally:
        await drive.session.close()


async def test_queued_input_does_not_pass_after_a_notice_followed_by_fast_resume():
    drive = Driven(Page(CHECK))
    await drive.begin()
    try:
        await drive.step(READ)
        await drive.step(MOVE, 2)
        await drive.answered(1)
        await drive.send("resume", task="t1")
        assert (await drive.answered(2)).outcome == "not_run"
        assert drive.desk.calls == [READ]
    finally:
        await drive.session.close()


@pytest.mark.parametrize("partial", ["unchanged", "unavailable", "diff"])
async def test_partial_tree_cannot_clear_a_human_handoff(partial):
    drive = Driven(Page(CHECK))
    await drive.begin()
    try:
        await drive.step(READ)
        await drive.answered(1)
        await drive.send("resume", task="t1")
        drive.desk.text = f"Window: Notes\nTree: {partial}\n"
        await drive.step(READ, 2)
        await drive.answered(2)
        await drive.step(CLICK, 3)
        assert (await drive.answered(3)).outcome == "not_run"
        assert drive.desk.calls == [READ, FULL]
    finally:
        await drive.session.close()


@pytest.mark.parametrize("step", [MOVE, CLICK, TYPE])
async def test_resume_does_not_dispatch_input_that_arrived_during_a_manual_pause(step):
    drive = Driven(Page(), confirm=False)
    await drive.begin()
    try:
        await drive.send("pause", task="t1")
        await drive.step(step)
        await drive.send("resume", task="t1")
        assert (await drive.answered(1)).outcome == "not_run" and not drive.desk.calls
    finally:
        await drive.session.close()
