from openskydive_bridge.remote_state import RemoteState


def event(kind, task="t1", **fields):
    return {"dir": "event", "type": kind, "task": task, **fields}


def after(*events):
    state = RemoteState()
    for item in events:
        state.apply(item)
    return state


def test_nothing_has_been_seen_at_first():
    state = RemoteState()
    assert (state.current, state.busy) == (None, False)


def test_thinking_for_a_new_task_starts_it():
    state = after(event("thinking"))
    assert state.current.as_dict() == {"task": "t1", "phase": "working", "steps": []}
    assert state.busy


def test_steps_are_collected_by_title_in_order():
    state = after(event("thinking"), event("step", n=1, title="Reading the window", dry=False),
                  event("thinking"), event("step", n=2, title="Clicking Export", dry=False))
    assert state.current.steps == ["Reading the window", "Clicking Export"]


def test_guidance_counts_as_a_step_shown():
    state = after(event("thinking"), event("guide", n=1, total=0, title="Click Export, top right", shape="none",
                                           x=0, y=0, w=0, h=0, label="Click Export, top right"))
    assert state.current.steps == ["Click Export, top right"]


def test_done_finishes_the_task_with_its_summary():
    state = after(event("thinking"), event("done", summary="Saved Q3-revenue.pdf to Desktop", steps=4))
    assert state.current.as_dict() == {
        "task": "t1", "phase": "done", "steps": [], "summary": "Saved Q3-revenue.pdf to Desktop",
    }
    assert not state.busy and state.current.finished


def test_failed_finishes_the_task_with_what_went_wrong():
    state = after(event("thinking"), event("failed", reason="Couldn't find Export in Ledger", detail="nothing changed"))
    assert state.current.as_dict() == {
        "task": "t1", "phase": "failed", "steps": [], "failure": "Couldn't find Export in Ledger (nothing changed)",
    }
    assert not state.busy


def test_a_failure_without_detail_is_just_its_reason():
    state = after(event("thinking"), event("failed", reason="No model", detail=""))
    assert state.current.failure == "No model"


def test_stopped_finishes_the_task():
    state = after(event("thinking"), event("stopped"))
    assert state.current.phase == "stopped" and not state.busy


def test_a_question_means_the_task_waits_for_the_user():
    state = after(event("thinking"), event("confirm", id="c1", question="Send this reply to Mara?", allow="Send"))
    assert state.current.as_dict() == {
        "task": "t1", "phase": "waiting_for_user", "steps": [], "waiting_for": "Send this reply to Mara?",
    }
    assert state.busy


def test_a_questions_picture_is_not_relayed():
    preview = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
    state = after(event("thinking"), event("confirm", id="c1", question="Allow clicks in this area?", allow="Allow",
                                           preview=preview))
    assert state.current.as_dict() == {
        "task": "t1", "phase": "waiting_for_user", "steps": [], "waiting_for": "Allow clicks in this area?",
    }
    assert "base64" not in repr(vars(state.current))


def test_the_next_step_means_the_question_was_answered():
    state = after(event("thinking"), event("confirm", id="c1", question="Send?", allow="Send"),
                  event("step", n=1, title="Send the reply", dry=False))
    assert state.current.as_dict() == {"task": "t1", "phase": "working", "steps": ["Send the reply"]}


def test_paused_and_resumed_are_phases_of_a_running_task():
    paused = after(event("thinking"), event("paused", reason="You are using the mouse or keyboard"))
    assert paused.current.as_dict() == {
        "task": "t1", "phase": "paused", "steps": [], "waiting_for": "You are using the mouse or keyboard",
    }
    assert paused.busy
    paused.apply(event("resumed"))
    assert paused.current.as_dict() == {"task": "t1", "phase": "working", "steps": []}


def test_a_task_first_seen_part_way_is_followed():
    state = after(event("step", n=3, title="Clicking Export", dry=False))
    assert state.current.as_dict() == {"task": "t1", "phase": "working", "steps": ["Clicking Export"]}


def test_an_accepted_task_is_known_before_its_first_event():
    state = RemoteState()
    view = state.accepted("t1")
    assert view is state.task("t1") is state.current
    assert view.as_dict() == {"task": "t1", "phase": "working", "steps": []} and state.busy


def test_accepting_a_task_already_under_way_keeps_what_is_known_of_it():
    state = after(event("thinking"), event("step", n=1, title="Reading the window", dry=False))
    assert state.accepted("t1").steps == ["Reading the window"]


def test_the_first_events_of_an_accepted_task_carry_on_from_it():
    state = RemoteState()
    view = state.accepted("t1")
    state.apply(event("thinking"))
    state.apply(event("step", n=1, title="Reading the window", dry=False))
    assert view.steps == ["Reading the window"] and state.task("t1") is view


def test_a_new_task_becomes_the_current_one_and_the_old_one_is_kept():
    state = after(event("thinking"), event("step", n=1, title="One", dry=False), event("done", summary="First", steps=1),
                  event("thinking", task="t2"))
    assert state.current.id == "t2"
    assert state.task("t1").summary == "First" and state.task("t1").steps == ["One"]


def test_a_follow_up_runs_the_same_task_again_from_step_one():
    state = after(event("thinking"), event("step", n=1, title="One", dry=False), event("done", summary="First", steps=1),
                  event("thinking"), event("step", n=1, title="Two", dry=False))
    assert state.current.as_dict() == {"task": "t1", "phase": "working", "steps": ["Two"]}


def test_an_unknown_task_is_not_known():
    assert after(event("thinking")).task("t9") is None


def test_only_so_many_finished_tasks_are_remembered():
    state = RemoteState(remember=2)
    for name in ("t1", "t2", "t3"):
        state.apply(event("thinking", task=name))
        state.apply(event("done", task=name, summary=name, steps=0))
    assert state.task("t1") is None and state.task("t2").summary == "t2" and state.current.id == "t3"


def test_losing_the_app_ends_a_running_task_as_lost():
    state = after(event("thinking"))
    state.lost()
    assert state.current.as_dict() == {
        "task": "t1", "phase": "lost", "steps": [], "failure": "The connection to Vayun was lost",
    }
    assert not state.busy and state.current.finished


def test_losing_the_app_leaves_a_finished_task_as_it_was():
    state = after(event("thinking"), event("done", summary="Saved", steps=0))
    state.lost()
    assert state.current.phase == "done"


def test_events_that_are_not_about_progress_change_nothing():
    state = after(event("thinking"), event("heard", text="Export", final=False), event("undone", summary="Moved back"),
                  event("teleport"))
    assert state.current.as_dict() == {"task": "t1", "phase": "working", "steps": []}


def test_an_event_without_a_task_is_ignored():
    state = after({"dir": "event", "type": "thinking"}, {"dir": "event", "type": "step", "task": 7})
    assert state.current is None


def test_a_step_finishing_during_a_pause_does_not_end_the_pause():
    state = after(event("thinking"), event("step", n=1, title="One", dry=False), event("paused", reason="Paused"),
                  event("thinking"))
    assert state.current.phase == "paused"
