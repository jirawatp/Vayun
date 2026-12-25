import asyncio
import json
import socket
import weakref
from pathlib import Path, PureWindowsPath

import pytest

from openskydive_bridge.app_link import AppLink, AppRefused, AppUnavailable, Endpoint, is_event, is_reply, mcp_file, read_endpoint

from .fake_app import TOKEN, FakeApp, until

HOME = Path("/Users/mara")


def test_the_file_is_wherever_the_environment_says():
    assert mcp_file({"VAYUN_MCP_FILE": "/tmp/x/mcp.json"}, "darwin", HOME) == Path("/tmp/x/mcp.json")


def test_on_a_mac_the_file_is_in_application_support():
    assert mcp_file({}, "darwin", HOME) == HOME / "Library/Application Support/com.jirawatp.vayun/mcp.json"


def test_on_windows_the_file_is_in_appdata():
    env = {"APPDATA": r"C:\Users\mara\AppData\Roaming"}
    found = mcp_file(env, "win32", Path(r"C:\Users\mara"))
    assert PureWindowsPath(found) == PureWindowsPath(r"C:\Users\mara\AppData\Roaming\com.jirawatp.vayun\mcp.json")


def test_on_linux_the_file_is_in_the_data_home():
    assert mcp_file({}, "linux", HOME) == HOME / ".local/share/com.jirawatp.vayun/mcp.json"
    assert mcp_file({"XDG_DATA_HOME": "/data"}, "linux", HOME) == Path("/data/com.jirawatp.vayun/mcp.json")


def test_the_file_gives_the_port_and_token(tmp_path):
    path = tmp_path / "mcp.json"
    path.write_text(json.dumps({"port": 49152, "token": "abc123"}))
    assert read_endpoint(path) == Endpoint(port=49152, token="abc123")


def test_no_file_means_the_app_is_not_available(tmp_path):
    with pytest.raises(AppUnavailable):
        read_endpoint(tmp_path / "mcp.json")


@pytest.mark.parametrize(
    "content",
    ["", "not json", "[]", '{"port": 49152}', '{"token": "abc"}', '{"port": "49152", "token": "abc"}',
     '{"port": 49152, "token": ""}', '{"port": 0, "token": "abc"}', '{"port": true, "token": "abc"}'],
)
def test_a_file_that_cannot_be_used_means_the_app_is_not_available(tmp_path, content):
    path = tmp_path / "mcp.json"
    path.write_text(content)
    with pytest.raises(AppUnavailable):
        read_endpoint(path)


def test_the_error_says_what_the_user_can_do():
    assert str(AppUnavailable()) == "Vayun is not running, or MCP is off in Settings → Privacy and safety"


def test_the_token_is_never_shown_when_an_endpoint_is_printed():
    assert "abc123" not in repr(Endpoint(port=49152, token="abc123"))


def unused_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


async def test_nothing_listening_means_the_app_is_not_available():
    with pytest.raises(AppUnavailable):
        await AppLink.open(Endpoint(port=unused_port(), token=TOKEN))


async def test_the_first_line_sent_is_the_token():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        assert json.loads(app.first_lines[0]) == {"token": TOKEN}
        await link.close()


async def test_a_wrong_token_is_a_refusal_that_says_what_to_do():
    async with FakeApp() as app:
        with pytest.raises(AppRefused) as error:
            await AppLink.open(Endpoint(app.port, "wrong"))
        assert str(error.value) == (
            "Vayun refused the connection; restart it or turn MCP off and on again in Settings"
        )


def test_a_refusal_is_not_the_same_as_the_app_being_away():
    assert not issubclass(AppRefused, AppUnavailable) and not issubclass(AppUnavailable, AppRefused)


async def test_an_app_that_never_says_hello_is_a_refusal():
    async with FakeApp(greeting=None) as app:
        with pytest.raises(AppRefused):
            await AppLink.open(Endpoint(app.port, TOKEN), timeout=0.05)
        await until(lambda: not app.clients)


@pytest.mark.parametrize("greeting", ["not json", "[]", '{"type":"goodbye"}', '{"dir":"event","type":"thinking","task":"t1"}'])
async def test_anything_but_hello_first_is_a_refusal(greeting):
    async with FakeApp(greeting=greeting) as app:
        with pytest.raises(AppRefused):
            await AppLink.open(Endpoint(app.port, TOKEN))


async def test_a_message_reaches_the_app_as_one_json_line():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        await link.send({"type": "set_mode", "mode": "guide"})
        await link.send({"type": "stop"})
        await until(lambda: len(app.received) == 2)
        assert app.received == [{"type": "set_mode", "mode": "guide"}, {"type": "stop"}]
        await link.close()


async def collect(link, into):
    async for message in link.messages():
        into.append(message)


async def test_messages_arrive_in_order_until_the_app_closes():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        await until(lambda: app.clients)
        seen = []
        reading = asyncio.create_task(collect(link, seen))
        await app.emit("thinking", task="t1")
        await app.raw('{"type":"accepted","task":"t1"}')
        await app.emit("done", task="t1", summary="Saved", steps=0)
        await app.drop_clients()
        await asyncio.wait_for(reading, 2)
        assert seen == [
            {"dir": "event", "type": "thinking", "task": "t1"},
            {"type": "accepted", "task": "t1"},
            {"dir": "event", "type": "done", "task": "t1", "summary": "Saved", "steps": 0},
        ]
        assert link.closed


async def test_the_hello_is_not_one_of_the_messages():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        await until(lambda: app.clients)
        seen = []
        reading = asyncio.create_task(collect(link, seen))
        await app.drop_clients()
        await asyncio.wait_for(reading, 2)
        assert seen == []


async def test_idle_readers_release_the_previous_frame_and_reply(monkeypatch):
    from openskydive_bridge import app_link
    from openskydive_bridge.remote_control import RemoteControl

    # A screenshot can be several MiB. Track both copies independently, without
    # depending on the allocator or sending a new message to clear the old one.
    class Frame(bytearray):
        pass

    class Reply(dict):
        pass

    decode = app_link._message
    read = AppLink._read_line
    held = {}

    async def tracked_line(link):
        return Frame(await read(link))

    def tracked_message(line):
        message = decode(line)
        if message and app_link.is_step_answer(message):
            message = Reply(message)
            held.update(frame=weakref.ref(line), reply=weakref.ref(message))
        return message

    monkeypatch.setattr(AppLink, "_read_line", tracked_line)
    monkeypatch.setattr(app_link, "_message", tracked_message)
    async with FakeApp() as app:
        remote = RemoteControl(lambda: AppLink.open(Endpoint(app.port, TOKEN)))
        try:
            await remote.begin("Read the screen", "dry")
            task = asyncio.create_task(remote.act("Read", "computer.read()"))
            await until(lambda: app.steps())
            picture = {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
            await app.answer_step(app.steps()[0][0], content=[picture])
            result = await asyncio.wait_for(task, 2)
            assert result.content == (picture,)
            assert {name: ref() is None for name, ref in held.items()} == {"frame": True, "reply": True}
            assert remote.connected
        finally:
            await remote.close()


async def test_lines_that_are_not_json_objects_are_skipped():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        await until(lambda: app.clients)
        seen = []
        reading = asyncio.create_task(collect(link, seen))
        for line in ("not json", "[]", "7", ""):
            await app.raw(line)
        await app.emit("thinking", task="t1")
        await app.drop_clients()
        await asyncio.wait_for(reading, 2)
        assert seen == [{"dir": "event", "type": "thinking", "task": "t1"}]


@pytest.mark.parametrize(
    ("message", "event", "reply"),
    [({"dir": "event", "type": "thinking", "task": "t1"}, True, False),
     ({"type": "accepted", "task": "t1"}, False, True),
     ({"type": "rejected", "reason": "busy"}, False, True),
     ({"dir": "command", "type": "stop", "task": "t1"}, False, False),
     ({"type": "hello"}, False, False)],
)
def test_events_and_replies_are_told_apart_by_their_shape(message, event, reply):
    assert (is_event(message), is_reply(message)) == (event, reply)


async def test_sending_on_a_link_the_app_closed_says_the_app_is_not_available():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        await until(lambda: app.clients)
        await app.drop_clients()
        await asyncio.wait_for(collect(link, []), 2)
        with pytest.raises(AppUnavailable):
            await link.send({"type": "stop"})


async def test_closing_the_link_ends_its_messages():
    async with FakeApp() as app:
        link = await AppLink.open(Endpoint(app.port, TOKEN))
        reading = asyncio.create_task(collect(link, []))
        await asyncio.sleep(0.01)
        await link.close()
        await asyncio.wait_for(reading, 2)
        assert link.closed
