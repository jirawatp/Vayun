"""Long-running bridges retain recent Drive tasks without evicting local conversations."""

from openskydive_bridge.driver import Driving
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.session import Session

from .test_driving import Desk, command
from .test_session import Scripted, plays


async def drive(session, task):
    await session.handle(command("drive", task=task, mode="dry", text="Test"))
    await session.handle(command("finish", task=task, summary="Done"))
    await session._worker


async def test_only_the_twenty_most_recent_drive_conversations_are_kept():
    desk = Desk()
    session = Session(Scripted(), lambda event: None, scope=EveryApp(), driving=Driving(desk, lambda answer: None))
    try:
        for i in range(60):
            await drive(session, f"d{i}")
        assert len(session._conversations) == 20
        assert set(session._conversations) == {f"d{i}" for i in range(40, 60)}
        assert desk.turns == 60 and not desk.calls
    finally:
        await session.close()


async def test_reusing_a_drive_id_refreshes_it_and_local_turns_survive_drive_eviction():
    agent = Scripted(plays(), plays(), plays(), plays())
    session = Session(agent, lambda event: None, scope=EveryApp(), driving=Driving(Desk(), lambda answer: None))
    try:
        await drive(session, "again")
        old = session._conversations["again"]
        for i in range(19):
            await drive(session, f"d{i}")
        await drive(session, "again")
        fresh = session._conversations["again"]
        assert fresh != old
        await drive(session, "next")
        assert "d0" not in session._conversations and session._conversations["again"] == fresh

        # One Drive is continued locally. Another id is reused for a fresh local task.
        await session.handle(command("follow_up", task="again", text="Continue", previous_request="Old goal"))
        await session._worker
        assert agent.conversations[0][1] == fresh and "Old goal" not in agent.conversations[0][0]
        prior = session._conversations["next"]
        await session.handle(command("start", task="next", mode="dry", text="New task"))
        await session._worker
        assert agent.conversations[1][1] != prior
        for i in range(30):
            await drive(session, f"later{i}")
        for i, task in enumerate(("again", "next")):
            await session.handle(command("follow_up", task=task, text="Next"))
            await session._worker
            assert agent.conversations[i + 2][1] == agent.conversations[i][1]
        assert len(session._conversations) == 22
    finally:
        await session.close()
