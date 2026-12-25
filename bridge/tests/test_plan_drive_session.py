"""Send a real MCP plan through the test app socket to Session and a scripted display."""

import asyncio

import pytest

pytest.importorskip("mcp")

from .fake_app import FakeApp, until  # noqa: E402
from .test_driving import Desk, Driven  # noqa: E402
from .test_mcp_server import returned, serving  # noqa: E402

TREE = 'computer.app("Display").read(view="tree", full=True)'
WINDOWS = 'print(computer.list_windows(app_name="Display"))'
BUTTONS = ["One", "Two", "Three"]
CLICKS = [f'computer.app("Display").element({i}).click()' for i in range(1, 4)]


class Display(Desk):
    value = ""

    async def call(self, title, code):
        self.calls.append(code)
        if code == TREE:
            buttons = "".join(f"{i} button {name}\n" for i, name in enumerate(BUTTONS, 1))
            text = f'Window 0, App: "Display"\nTree: full\n{buttons}4 text {self.value or "0"}'
        elif code == WINDOWS:
            text = "app=0 window=0 'Display'"
        else:
            assert code == CLICKS[len(self.value)]
            self.value += str(len(self.value) + 1)
            text = "ok"
        return {"content": [{"type": "text", "text": text}], "isError": False}


@pytest.mark.parametrize("private", [False, True])
@pytest.mark.parametrize("decline_second", [False, True])
async def test_one_mcp_plan_checks_each_step_and_stops_on_denial(decline_second, private):
    from openskydive_bridge.scope import EveryApp, OneApp
    steps = [
        {"kind": "click", "element": i, "label": name, "title": f"Choose {name.lower()}",
         "risky": i == 2, "expect": {"kind": "tree_text", "text": "text " + "123"[:i]}}
        for i, name in enumerate(BUTTONS, 1)
    ]
    async with FakeApp() as app:
        server, remote = serving(app)
        await server.call_tool("begin", {"goal": "Choose the three buttons"})
        # With confirm-all off, the middle step still needs permission solely because of its mark.
        drive = Driven(Display(), confirm_all=not decline_second, scope=OneApp("Display") if private else EveryApp())
        await drive.send("drive", task=app.task, text="Choose the three buttons", mode="act")
        index = len(app.received)
        asked = []
        call = asyncio.create_task(server.call_tool("run_plan", {"app": "Display", "request_id": "p1", "steps": steps}))
        try:
            while True:
                await until(lambda: call.done() or len(app.received) > index)
                if call.done():
                    break
                message = app.received[index]
                index += 1
                assert message["type"] == "plan_step" and message["task"] == app.task
                assert message["risky"] is (message["code"] == CLICKS[1])
                # The desktop core routes the plan substep to the same bridge command as act.
                await drive.send("step", **{k: message[k] for k in ("id", "task", "title", "code", "risky")})
                while drive.events or not drive.answers:
                    await until(lambda: drive.events or drive.answers)
                    while drive.events:
                        event = drive.events.pop(0)
                        await app.emit(event.type, **event.fields)
                        if event.type == "confirm":
                            assert event.fields["step_id"] == message["id"]
                            assert not drive.answers and len(app.received) == index
                            asked.append(message["code"])
                            allow = not (decline_second and message["code"] == CLICKS[1])
                            await drive.send("answer", task=app.task, id=event.fields["id"], allow=allow)
                answer = drive.answers.pop(0)
                assert answer.id == message["id"]
                await app.answer_step(answer.id, answer.outcome, answer.content, answer.is_error, answer.note)

            result = returned(await call)
            assert result["complete"] is (not decline_second)
            assert asked == ([CLICKS[1]] if decline_second else CLICKS)
            assert drive.desk.value == ("1" if decline_second else "123")
            expected = [TREE, CLICKS[0], TREE]
            if not decline_second:
                expected += [CLICKS[1], TREE, CLICKS[2], TREE]
            assert [code for code in drive.desk.calls if code != WINDOWS] == expected
            if private:
                assert WINDOWS not in drive.desk.calls
            assert len(app.received) == index
            attempted = [code for _, _, code in app.steps() if code in CLICKS]
            assert attempted == (CLICKS[:2] if decline_second else CLICKS)
        finally:
            call.cancel()
            await asyncio.gather(call, return_exceptions=True)
            await drive.session.close()
            await remote.close()
