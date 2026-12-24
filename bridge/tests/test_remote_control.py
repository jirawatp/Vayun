import asyncio

import pytest

from openskydive_bridge.local_status import without_paths
from openskydive_bridge.app_link import AppLink, AppRefused, AppUnavailable, Endpoint
from openskydive_bridge.redact import Redactor
from openskydive_bridge.remote_control import NO_STEP_ANSWER, BadRequest, Busy, NoAnswer, Rejected, RemoteControl, for_caller

from .fake_app import TOKEN, FakeApp, until

QUICK = 0.05


def control(app, token=TOKEN, **options):
    return RemoteControl(lambda: AppLink.open(Endpoint(app.port, token)), **options)


async def absent():
    raise AppUnavailable()


async def test_a_task_that_is_not_waited_for_returns_its_id_at_once():
    async with FakeApp() as app:
        remote = control(app)
        assert await remote.run_task("Export this report", mode="dry", wait=False) == {
            "task": "app-1", "phase": "working", "steps": [],
        }
        assert app.received == [{"type": "run_task", "text": "Export this report", "mode": "dry"}]
        await remote.close()


async def test_a_waited_task_returns_its_outcome_summary_and_steps():
    async with FakeApp() as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, "Reading the window")
        await app.step(2, "Clicking Export")
        assert not running.done()
        await app.done("Saved Q3-revenue.pdf to Desktop", steps=2)
        assert await asyncio.wait_for(running, 2) == {
            "task": "app-1",
            "outcome": "done",
            "steps": ["Reading the window", "Clicking Export"],
            "summary": "Saved Q3-revenue.pdf to Desktop",
        }
        await remote.close()


async def test_a_waited_task_that_fails_returns_what_went_wrong():
    async with FakeApp() as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.emit("failed", reason="Couldn't find Export in Ledger", detail="nothing changed")
        assert await asyncio.wait_for(running, 2) == {
            "task": "app-1", "outcome": "failed", "steps": [],
            "failure": "Couldn't find Export in Ledger (nothing changed)",
        }
        await remote.close()


async def test_a_waited_task_the_user_stops_returns_stopped():
    async with FakeApp() as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.emit("stopped")
        assert (await asyncio.wait_for(running, 2))["outcome"] == "stopped"
        await remote.close()


async def test_without_the_app_the_error_says_what_to_do():
    remote = RemoteControl(absent)
    with pytest.raises(AppUnavailable) as error:
        await remote.run_task("Export this report")
    assert str(error.value) == "Vayun is not running, or MCP is off in Settings → Privacy and safety"


async def test_a_task_the_app_rejects_as_busy_is_reported_as_busy():
    async with FakeApp() as app:
        app.busy = True
        remote = control(app)
        with pytest.raises(Busy) as error:
            await remote.run_task("Export this report")
        assert str(error.value) == "Vayun is busy with another task"
        await remote.close()


async def test_a_second_task_is_rejected_by_the_app_while_the_first_runs():
    async with FakeApp() as app:
        remote = control(app)
        await remote.run_task("Export this report", wait=False)
        with pytest.raises(Busy):
            await remote.run_task("Now email it")
        assert [message["text"] for message in app.received] == ["Export this report", "Now email it"]
        assert (await remote.task_status())["task"] == "app-1"
        await remote.close()


async def test_a_rejection_for_another_reason_says_the_reason():
    async with FakeApp(answers=False) as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.received)
        await app.raw('{"type":"rejected","reason":"locked"}')
        with pytest.raises(Rejected) as error:
            await running
        assert str(error.value) == "Vayun did not take the task: locked"
        await remote.close()


async def test_an_app_that_does_not_answer_in_time_is_an_error_of_its_own():
    async with FakeApp(answers=False) as app:
        remote = control(app, accept_timeout=QUICK)
        with pytest.raises(NoAnswer) as error:
            await remote.run_task("Export this report")
        assert str(error.value) == "Vayun did not answer in time; check the app"
        await remote.close()


async def test_the_app_going_away_before_it_answers_means_it_is_not_available():
    async with FakeApp(answers=False) as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.received)
        await app.drop_clients()
        with pytest.raises(AppUnavailable):
            await running
        await remote.close()


async def test_the_task_followed_is_exactly_the_one_the_app_accepted():
    async with FakeApp(answers=False) as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.received)
        await app.emit("thinking", task="theirs")
        await app.emit("step", task="theirs", n=1, title="Their step", dry=False)
        await app.emit("done", task="theirs", summary="Theirs", steps=1)
        await app.raw('{"type":"accepted","task":"mine"}')
        await app.emit("thinking", task="mine")
        await app.emit("step", task="mine", n=1, title="My step", dry=False)
        await app.emit("done", task="mine", summary="Mine", steps=1)
        assert await asyncio.wait_for(running, 2) == {
            "task": "mine", "outcome": "done", "steps": ["My step"], "summary": "Mine",
        }
        await remote.close()


@pytest.mark.parametrize("accepts_before_thinking", [True, False])
async def test_it_does_not_matter_whether_the_answer_or_the_first_event_comes_first(accepts_before_thinking):
    async with FakeApp(accepts_before_thinking=accepts_before_thinking) as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, "Clicking Export")
        await app.done("Saved", steps=1)
        assert await asyncio.wait_for(running, 2) == {
            "task": "app-1", "outcome": "done", "steps": ["Clicking Export"], "summary": "Saved",
        }
        await remote.close()


async def test_a_late_answer_to_a_task_given_up_on_is_not_taken_for_the_next_one():
    async with FakeApp(answers=False) as app:
        remote = control(app, accept_timeout=QUICK)
        with pytest.raises(NoAnswer):
            await remote.run_task("Export this report")
        await app.raw('{"type":"accepted","task":"late"}')
        await until(lambda: remote.state.task("late") is not None)
        with pytest.raises(NoAnswer):
            await remote.run_task("Now email it")
        await remote.close()


async def test_a_wrong_token_is_reported_as_a_refusal():
    async with FakeApp() as app:
        remote = control(app, token="wrong")
        with pytest.raises(AppRefused):
            await remote.run_task("Export this report")
        with pytest.raises(AppRefused):
            await remote.task_status()
        await remote.close()


async def test_waiting_gives_up_after_the_time_limit_with_the_status_so_far():
    async with FakeApp() as app:
        remote = control(app, wait_timeout=QUICK)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, "Reading the window")
        await app.emit("confirm", id="c1", question="Send this reply to Mara?", allow="Send")
        assert await asyncio.wait_for(running, 2) == {
            "task": "app-1",
            "outcome": "still_running",
            "phase": "waiting_for_user",
            "steps": ["Reading the window"],
            "waiting_for": "Send this reply to Mara?",
            "note": "Still running. Call task_status to check on it, or stop to end it.",
        }
        await remote.close()


async def test_the_app_going_away_ends_the_wait_with_the_task_lost():
    async with FakeApp() as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, "Reading the window")
        await app.drop_clients()
        assert await asyncio.wait_for(running, 2) == {
            "task": "app-1", "outcome": "lost", "steps": ["Reading the window"],
            "failure": "The connection to Vayun was lost",
        }
        await remote.close()


async def test_status_before_anything_ran_is_idle():
    async with FakeApp() as app:
        remote = control(app)
        assert await remote.task_status() == {"phase": "idle"}
        await remote.close()


async def test_status_shows_a_running_task_and_what_it_waits_for():
    async with FakeApp() as app:
        remote = control(app)
        await remote.run_task("Reply to Mara", wait=False)
        await app.step(1, "Reading the window")
        await app.emit("confirm", id="c1", question="Send this reply to Mara?", allow="Send")
        await until(lambda: remote.state.current.phase == "waiting_for_user")
        assert await remote.task_status() == {
            "task": "app-1", "phase": "waiting_for_user", "steps": ["Reading the window"],
            "waiting_for": "Send this reply to Mara?",
        }
        await remote.close()


async def test_status_keeps_the_last_task_after_it_finished():
    async with FakeApp() as app:
        remote = control(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.done("Saved", steps=0)
        await running
        assert await remote.task_status() == {"task": "app-1", "phase": "done", "steps": [], "summary": "Saved"}
        await remote.close()


async def test_status_follows_a_task_the_user_started_in_the_app():
    async with FakeApp() as app:
        remote = control(app)
        await remote.task_status()
        await until(lambda: app.clients)
        await app.begin()
        await app.step(1, "Reading the window")
        await until(lambda: remote.state.current and remote.state.current.steps)
        assert await remote.task_status() == {"task": "app-1", "phase": "working", "steps": ["Reading the window"]}
        await remote.close()


async def test_status_without_the_app_is_an_error():
    with pytest.raises(AppUnavailable):
        await RemoteControl(absent).task_status()


async def test_stop_asks_the_app_and_reports_the_task_stopped():
    async with FakeApp() as app:
        remote = control(app)
        await remote.run_task("Export this report", wait=False)
        assert await remote.stop() == {"task": "app-1", "phase": "stopped", "steps": []}
        assert app.received[-1] == {"type": "stop"}
        await remote.close()


async def test_stop_with_nothing_running_still_asks_and_reports_idle():
    async with FakeApp() as app:
        remote = control(app)
        assert await remote.stop() == {"phase": "idle"}
        await until(lambda: app.received)
        assert app.received == [{"type": "stop"}]
        await remote.close()


async def test_set_mode_tells_the_app():
    async with FakeApp() as app:
        remote = control(app)
        assert await remote.set_mode("guide") == {"mode": "guide"}
        await until(lambda: app.received)
        assert app.received == [{"type": "set_mode", "mode": "guide"}]
        await remote.close()


async def test_an_unknown_mode_is_refused_before_anything_is_sent():
    async with FakeApp() as app:
        remote = control(app)
        with pytest.raises(BadRequest) as error:
            await remote.set_mode("fly")
        with pytest.raises(BadRequest):
            await remote.run_task("Export this report", mode="fly")
        assert str(error.value) == "Unknown mode 'fly'. Use act, dry or guide."
        assert app.first_lines == []


async def test_a_task_needs_some_text():
    with pytest.raises(BadRequest) as error:
        await RemoteControl(absent).run_task("   ")
    assert str(error.value) == "Say what the task is."


async def test_calls_share_one_connection():
    async with FakeApp() as app:
        remote = control(app)
        await remote.task_status()
        await remote.set_mode("dry")
        await remote.run_task("Export this report", wait=False)
        assert len(app.first_lines) == 1
        await remote.close()


async def test_after_the_app_restarts_the_next_call_connects_again():
    async with FakeApp() as app:
        remote = control(app)
        await remote.task_status()
        await until(lambda: app.clients)
        await app.drop_clients()
        await until(lambda: not remote.connected)
        assert (await remote.run_task("Export this report", wait=False))["task"] == "app-1"
        assert len(app.first_lines) == 2
        await remote.close()


async def test_closing_lets_go_of_the_connection():
    async with FakeApp() as app:
        remote = control(app)
        await remote.task_status()
        await until(lambda: app.clients)
        await remote.close()
        await until(lambda: not app.clients)


async def test_an_acceptance_that_names_no_task_is_not_an_answer():
    async with FakeApp(answers=False) as app:
        remote = control(app, accept_timeout=QUICK)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.received)
        await app.raw('{"type":"accepted"}')
        with pytest.raises(NoAnswer):
            await running
        await remote.close()


PICTURE = {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}


async def begun(app, mode="act"):
    remote = control(app)
    started = await remote.begin("Mail the report to Dana", mode)
    return remote, started


async def test_begin_claims_the_overlay_and_names_the_task():
    async with FakeApp() as app:
        remote, started = await begun(app, mode="guide")
        assert started == {"task": "app-1", "mode": "guide", "phase": "working"}
        assert app.received == [{"type": "begin", "text": "Mail the report to Dana", "mode": "guide"}]
        await remote.close()


async def test_begin_is_refused_while_another_task_runs():
    async with FakeApp() as app:
        app.busy = True
        with pytest.raises(Busy):
            await control(app).begin("Mail it", "act")


async def test_a_step_goes_to_the_driven_task_and_returns_what_the_bridge_answered():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Look at Mail", "computer.app('Mail').read()"))
        await until(lambda: app.steps())
        step_id, title, code = app.steps()[0]
        assert (title, code) == ("Look at Mail", "computer.app('Mail').read()")
        assert app.received[-1]["task"] == "app-1"
        await app.answer_step(step_id, content=[PICTURE])
        result = await asyncio.wait_for(acting, 2)
        assert result.status == {"task": "app-1", "outcome": "ran", "phase": "working"}
        assert result.content == (PICTURE,)
        await remote.close()


async def test_a_step_that_was_not_run_says_why():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Send it", "mail.click()"))
        await until(lambda: app.steps())
        await app.answer_step(app.steps()[0][0], outcome="not_run", note="Not run: the user chose Skip.")
        result = await asyncio.wait_for(acting, 2)
        assert result.status["outcome"] == "not_run" and result.status["note"] == "Not run: the user chose Skip."
        await remote.close()


async def test_a_step_the_user_stopped_comes_back_as_stopped_by_user():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Send it", "mail.click()"))
        await until(lambda: app.steps())
        await app.emit("stopped")
        await app.answer_step(app.steps()[0][0], outcome="stopped", note="The user stopped the task.")
        result = await asyncio.wait_for(acting, 2)
        assert result.status["outcome"] == "stopped_by_user" and result.status["phase"] == "stopped"
        await remote.close()


async def test_after_the_task_ends_a_step_is_not_sent():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        await app.emit("stopped")
        await until(lambda: remote.state.current.finished)
        result = await remote.act("Look", "computer.read()")
        assert result.status["outcome"] == "stopped_by_user" and app.steps() == []
        await remote.close()


async def test_a_step_without_begin_is_a_bad_request():
    async with FakeApp() as app:
        with pytest.raises(BadRequest):
            await control(app).act("Look", "computer.read()")


async def test_a_step_whose_answer_never_comes_says_so():
    async with FakeApp() as app:
        remote = control(app, wait_timeout=QUICK)
        await remote.begin("Mail it", "act")
        result = await remote.act("Look", "computer.read()")
        assert result.status == {"task": "app-1", "outcome": "no_answer", "phase": "working", "note": NO_STEP_ANSWER}
        await remote.close()


async def test_finish_sends_the_summary_and_returns_the_outcome():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        finishing = asyncio.create_task(remote.finish("Mailed it to Dana"))
        await until(lambda: app.received[-1].get("type") == "finish")
        assert app.received[-1] == {"type": "finish", "task": "app-1", "summary": "Mailed it to Dana"}
        await app.done("Mailed it to Dana", steps=2)
        assert (await asyncio.wait_for(finishing, 2))["outcome"] == "done"
        with pytest.raises(BadRequest):
            await remote.act("Look", "computer.read()")
        await remote.close()


async def test_a_step_whose_bridge_died_returns_the_failure():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Look", "computer.read()"))
        await until(lambda: app.steps())
        await app.emit("failed", reason="The agent stopped unexpectedly", detail="something may have changed")
        result = await asyncio.wait_for(acting, 2)
        assert result.status == {
            "task": "app-1", "outcome": "failed", "phase": "failed",
            "failure": "The agent stopped unexpectedly (something may have changed)",
        }
        await remote.close()


async def test_a_step_whose_app_went_away_says_the_connection_was_lost():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Look", "computer.read()"))
        await until(lambda: app.steps())
        await app.drop_clients()
        result = await asyncio.wait_for(acting, 2)
        assert result.status["outcome"] == "failed" and result.status["phase"] == "lost"
        assert result.status["failure"] == "The connection to Vayun was lost"


async def test_a_step_whose_code_raised_is_marked_as_an_error():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        acting = asyncio.create_task(remote.act("Look", "computer.raed()"))
        await until(lambda: app.steps())
        await app.answer_step(app.steps()[0][0], is_error=True, content=[{"type": "text", "text": "AttributeError"}])
        result = await asyncio.wait_for(acting, 2)
        assert result.status == {"task": "app-1", "outcome": "ran", "phase": "working", "is_error": True}
        await remote.close()


async def test_a_step_after_the_user_stopped_reports_only_where_the_task_is():
    async with FakeApp() as app:
        remote, _ = await begun(app)
        await app.emit("stopped")
        await until(lambda: remote.state.current.finished)
        assert (await remote.act("Look", "computer.read()")).status == {
            "task": "app-1", "outcome": "stopped_by_user", "phase": "stopped",
        }
        await remote.close()


async def test_a_task_the_person_started_shows_where_it_stands_and_nothing_the_app_left_out():
    # Of a task the person started in the overlay, the app sends remote clients only its phase.
    async with FakeApp() as app:
        remote = control(app)
        assert await remote.task_status() == {"phase": "idle"}
        await app.emit("thinking", task="local-1")
        await app.emit("confirm", task="local-1")
        await until(lambda: remote.state.current and remote.state.current.phase == "waiting_for_user")
        assert await remote.task_status() == {"task": "local-1", "phase": "waiting_for_user", "steps": []}
        await app.emit("paused", task="local-1", resumable=True)
        await until(lambda: remote.state.current.phase == "paused")
        assert await remote.task_status() == {"task": "local-1", "phase": "paused", "steps": []}
        await app.emit("failed", task="local-1")
        await until(lambda: remote.state.current.phase == "failed")
        assert await remote.task_status() == {"task": "local-1", "phase": "failed", "steps": []}
        await app.emit("thinking", task="local-2")
        await app.emit("done", task="local-2")
        await until(lambda: remote.state.current.id == "local-2" and remote.state.current.phase == "done")
        assert await remote.task_status() == {"task": "local-2", "phase": "done", "steps": []}
        await remote.close()


SPACED_HOME = "/Users/Mara Lee/Documents/Q3 report.pdf"
KEY_SHAPED = "sk-ant-api03-abcdefghijklmnop1234567890"
KNOWN_KEY = "exampleKeyValue-7f3a9c"


def scrubbing(app):
    return control(app, scrub=for_caller(Redactor((KNOWN_KEY,))))


async def test_a_task_reaches_the_caller_with_no_key_and_no_users_folder_in_its_texts():
    async with FakeApp() as app:
        remote = scrubbing(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, f"Opening {SPACED_HOME}")
        await app.emit("confirm", id="c1", question=f"Upload {SPACED_HOME} with {KEY_SHAPED}?")
        # The fake app can become busy before the client has read its acceptance.
        await until(lambda: remote.state.current and remote.state.current.phase == "waiting_for_user")
        status = await remote.task_status()
        assert status["waiting_for"] == "Upload ~/Documents/Q3 report.pdf with [redacted]?"
        await app.emit("paused", reason=f"You are using {KNOWN_KEY}", resumable=True)
        await until(lambda: remote.state.current.phase == "paused")
        assert (await remote.task_status())["waiting_for"] == "You are using [redacted]"
        await app.emit("failed", reason="Couldn't upload", detail=f"C:\\Users\\Mara Lee\\key.txt held {KEY_SHAPED}")
        result = await asyncio.wait_for(running, 2)
        assert result == {
            "task": "app-1", "outcome": "failed", "steps": ["Opening ~/Documents/Q3 report.pdf"],
            "failure": "Couldn't upload (~\\key.txt held [redacted])",
        }
        text = str(result) + str(status)
        assert "Mara" not in text and KEY_SHAPED not in text and KNOWN_KEY not in text
        await remote.close()


async def test_a_done_summary_reaches_the_caller_without_a_users_folder():
    async with FakeApp() as app:
        remote = scrubbing(app)
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.done(f"Saved to {SPACED_HOME} and /home/mara lee/out.csv; key {KNOWN_KEY}", steps=1)
        result = await asyncio.wait_for(running, 2)
        assert result["summary"] == "Saved to ~/Documents/Q3 report.pdf and ~/out.csv; key [redacted]"
        await remote.close()


async def test_a_steps_note_is_scrubbed_and_what_the_step_returned_is_not():
    async with FakeApp() as app:
        remote = control(app, scrub=for_caller(Redactor((KNOWN_KEY,))))
        await remote.begin("Mail the report to Dana", "act")
        acting = asyncio.create_task(remote.act("Read it", "computer.app('Finder').read()"))
        await until(lambda: app.steps())
        shown = {"type": "text", "text": f"Path bar: {SPACED_HOME}"}
        await app.answer_step(app.steps()[0][0], content=[shown], is_error=True,
                              note=f"FileNotFoundError: {SPACED_HOME} ({KEY_SHAPED})")
        result = await asyncio.wait_for(acting, 2)
        assert result.status["note"] == "FileNotFoundError: ~/Documents/Q3 report.pdf ([redacted])"
        assert result.content == (shown,)
        await remote.close()


@pytest.mark.parametrize("home", ["/home/done", "/home/app", "/home/saved", "C:\\Users\\Thinking"])
async def test_a_users_name_that_is_also_a_protocol_word_leaves_the_events_protocol_fields_alone(home):
    # The scrub takes this machine's user name out wherever it shows; an event's type and task id are not text.
    async with FakeApp() as app:
        remote = control(app, scrub=lambda text: without_paths(text, home))
        running = asyncio.create_task(remote.run_task("Export this report"))
        await until(lambda: app.busy)
        await app.step(1, "Thinking about done")
        await app.done("Saved it; done", steps=1)
        result = await asyncio.wait_for(running, 2)
        assert result["task"] == "app-1" and result["outcome"] == "done"
        name = home.replace("\\", "/").rsplit("/", 1)[1].lower()
        assert name not in (" ".join(result["steps"]) + result["summary"]).lower()
        await remote.close()


def test_the_caller_scrub_reads_known_keys_from_the_environment():
    scrub = for_caller(Redactor.from_env({"ANTHROPIC_API_KEY": KNOWN_KEY}))
    assert scrub(f"key {KNOWN_KEY} at /Users/Mara Lee/x") == "key [redacted] at ~/x"
