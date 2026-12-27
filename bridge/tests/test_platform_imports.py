"""Exercise the packaged session without optional platform modules or a desktop."""
import asyncio
import importlib
import sys

import openskydive_bridge

from . import test_session as harness


async def test_windows_session_and_steering_work_without_the_macos_textedit_module(monkeypatch):
    monkeypatch.setattr(sys, "platform", "win32")
    monkeypatch.setitem(sys.modules, "openskydive_bridge.textedit_save", None)
    # Exercise both imports afresh even when the suite collected the checkout modules first.
    for name in ("session", "authorizer"):
        monkeypatch.delattr(openskydive_bridge, name)
        monkeypatch.delitem(sys.modules, f"openskydive_bridge.{name}")
    fresh = importlib.import_module("openskydive_bridge.session")
    monkeypatch.setattr(harness, "Session", fresh.Session)

    started, finish = asyncio.Event(), asyncio.Event()
    checks = []

    async def script(emit, authorize):
        checks.append(authorize.save)
        started.set()
        await finish.wait()
        checks.append(authorize.save)
        return "Done"

    agent = harness.Scripted(script)
    agent.steer = lambda text: True
    overlay = harness.Overlay(agent)
    try:
        await overlay.send("start", task="t1", mode="act", text="Save /tmp/first.txt")
        await asyncio.wait_for(started.wait(), 2)
        await overlay.send("follow_up", task="t1", text="Save /tmp/second.txt", steer=True)
        finish.set()
        await overlay.until("done")
        assert overlay.of("steer")[0].fields["state"] == "taken"
        assert checks == [None, None]
    finally:
        finish.set()
        await overlay.session.close()


def test_disabled_local_tools_do_not_load_the_click_loop(monkeypatch):
    from openskydive_bridge import local_status

    for name in ("local_status", "point_check", "watch_click"):
        monkeypatch.delattr(openskydive_bridge, name, raising=False)
        monkeypatch.delitem(sys.modules, f"openskydive_bridge.{name}", raising=False)
    for name in ("point_check", "watch_click"):
        monkeypatch.setitem(sys.modules, f"openskydive_bridge.{name}", None)
    status = importlib.import_module(local_status.__name__).status
    result = status({"VAYUN_LOCATE": "off"}, system="win32")
    assert result == {"agent": True, "locate": False, "watch_and_click": False,
                      "reason": "turned off with VAYUN_LOCATE", "stream": None}


async def test_windows_status_and_driver_text_work_without_linux_ocr(monkeypatch):
    from openskydive_bridge import jiuwen_agent, local_status, locate_model, point_check, watch_click
    from .test_watch_click import NEXT, POINT, driver_reply

    from openskydive_bridge import area_stream

    for name in ("screen_text", "shell_ui"):
        monkeypatch.delattr(openskydive_bridge, name, raising=False)
        monkeypatch.setitem(sys.modules, f"openskydive_bridge.{name}", None)
    for module in (local_status, watch_click, area_stream):
        monkeypatch.delattr(openskydive_bridge, module.__name__.split(".")[-1])
        monkeypatch.delitem(sys.modules, module.__name__)
    importlib.import_module(area_stream.__name__)
    status = importlib.import_module(local_status.__name__).status
    frames = importlib.import_module(watch_click.__name__).TextFrames
    monkeypatch.setattr(locate_model, "choose", lambda env: object())
    assert jiuwen_agent.area_possible({}, system="win32")
    assert status({}, "win32", backend=object(), idle=lambda: 5.0, stream=None)["watch_and_click"]

    asked = []

    async def authorize(title, code):
        asked.append(title)

    async def read(name, arguments):
        return driver_reply(NEXT, arguments["code"])

    frame, lines = await frames(read, authorize)("Wizard")
    assert any(line[0] == "Next" for line in lines["elements"])
    check = await point_check.text_checker(read, authorize)("Wizard", frame, *POINT)
    assert check.text == "Next"
    assert asked == ["Look at the app", "Check the point"]
