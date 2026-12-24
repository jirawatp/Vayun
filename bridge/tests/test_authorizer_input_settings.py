"""Changing input safeguards during an existing task, with a scripted desktop only."""

import asyncio

import pytest

from openskydive_bridge.arbiter import Arbiter
from openskydive_bridge.authorizer import Authorizer, INTERRUPTED, REPEAT_ENDED
from openskydive_bridge.confirmation import Confirmations
from openskydive_bridge.gate import Gate
from openskydive_bridge.hands_off import HandsOff
from openskydive_bridge.run import Run
from openskydive_bridge.scope import EveryApp

from .test_always_ask import CLICK, agreement
from .test_hands_busy import TimedDesk, area_loop, arguments, moving, once_each
from .test_task_policy import TREE, policy
from .test_watch_click import Desk, authorizer_for, clicks, loop

ORDINARY = "computer.app('Notes').element(2).click()"


def make_authorizer(gate=None):
    pending, events = Confirmations(), []
    run = Run("task", events.append)
    arbiter = Arbiter(lambda: pending.waiting)
    arbiter.begin(run.say)
    authorize = Authorizer(run, gate or Gate("act", EveryApp(), confirm=False), pending, arbiter,
                           on_refused=lambda *_: None)
    return authorize, pending, events


def change(authorize, *, all_steps=False, risky=True, hands=None):
    authorize.update_input_settings(confirm=risky, confirm_all=all_steps, hands_off=hands)


async def test_open_question_stays_open_and_its_answer_still_counts():
    authorize, pending, events = make_authorizer(Gate("act", EveryApp(), confirm_all=True))
    request = asyncio.create_task(authorize("Select", ORDINARY))
    await asyncio.sleep(0)
    change(authorize)
    assert pending.waiting and not request.done()
    pending.answer(events[0].fields["id"], True)
    assert await request is None and authorize.before_dispatch() is None
    assert not authorize.asks("Select", ORDINARY) and authorize.asks("Send", ORDINARY)


@pytest.mark.parametrize("title,flag,all_steps,blocked", [
    ("Select", False, True, True), ("Select", False, False, False),
    ("Send", False, False, True), ("Select", True, False, True),
])
async def test_tighter_settings_recheck_unasked_input_at_dispatch(title, flag, all_steps, blocked):
    authorize, _, _ = make_authorizer()
    assert await authorize(title, ORDINARY, risky=flag) is None
    change(authorize, all_steps=all_steps)
    assert authorize.before_dispatch() == (INTERRUPTED if blocked else None)


async def test_change_during_focus_wait_cannot_send_a_previously_allowed_click(monkeypatch):
    authorize, _, _ = make_authorizer()

    async def focus(code):
        change(authorize, all_steps=True)

    monkeypatch.setattr(authorize, "_show_app", focus)
    assert await authorize("Select", ORDINARY) == INTERRUPTED


async def test_enabling_hands_off_during_focus_wait_protects_active_input(monkeypatch):
    authorize, _, _ = make_authorizer()

    async def focus(code):
        change(authorize, hands=HandsOff(lambda: 0.0))

    monkeypatch.setattr(authorize, "_show_app", focus)
    assert await authorize("Select", ORDINARY) == INTERRUPTED


async def test_task_policy_still_protects_reads_when_the_switches_are_off():
    authorize, _, _ = make_authorizer(Gate("act", policy()))
    change(authorize, risky=False)
    assert authorize.asks("Look", TREE)
    assert await authorize.may_look(TREE)
    assert "individual" in await authorize("Look", TREE, probe=True)


@pytest.mark.parametrize("pending_change", [True, False])
async def test_individual_approval_invalidates_open_and_active_click_agreements(pending_change):
    authorize, pending, events = make_authorizer()
    token = agreement()
    request = asyncio.create_task(authorize("Next", CLICK, always_ask=True, repeat=token))
    await asyncio.sleep(0)
    assert pending.waiting
    if not pending_change:
        pending.answer(events[0].fields["id"], True)
        assert await request is None
        assert await authorize("Next", CLICK, repeat=token) is None
    change(authorize, all_steps=True)
    assert "individual" in await authorize("Next", CLICK, probe=True)
    change(authorize)
    if pending_change:
        pending.answer(events[0].fields["id"], True)
        assert await request
    else:
        assert authorize.before_dispatch() is not None
    assert await authorize("Next", CLICK, repeat=token) == REPEAT_ENDED


@pytest.mark.parametrize("area", [False, True])
async def test_revocation_between_authorization_and_a_repeat_click_stops_the_loop(area):
    if area:
        desk = TimedDesk(moving(12))
        clicker, authorize, _, said = area_loop(desk)
        request = arguments(most=2)
    else:
        desk = Desk()
        authorize, _, _ = authorizer_for()
        clicker = loop(desk)
        request = {"app": "Wizard", "target": "Next", "max_clicks": 2}

    async def update_after_check(title, code, **options):
        note = await authorize(title, code, **options)
        if options.get("repeat") is not None and not options.get("always_ask"):
            assert note is None
            change(authorize, all_steps=True)
            change(authorize)
        return note

    # The last check for a window covering the target can yield after the bridge let this click through.
    worker = clicker._area if area else clicker
    worker._authorize = update_after_check
    result = await clicker(request)
    assert result.ended == "held" and result.clicks == 0
    if area:
        assert not desk.sent
        once_each(said)
    else:
        assert not clicks(desk)
