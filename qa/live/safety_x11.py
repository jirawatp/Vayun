"""Linux takeover, typing and confirmation checks. Run only on a fresh Xvfb with its own session bus."""
from __future__ import annotations

import json
import os
import queue
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from bridge_task import Bridge, ENDINGS

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from tests.jiuwen_stand_ins import ScriptedModel, text_reply, tool_reply

TASK = "safety"
TITLE = "OSD test entry"
PAY = "Pay the invoice"
# A tiny local GTK window reports the text it actually received, independently of the driver.
ENTRY = """
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk
GLib.set_prgname("osd-entry")
window = Gtk.Window(title="OSD test entry")
window.set_wmclass("osd-entry", "osd-entry")
entry = Gtk.Entry()
entry.connect("changed", lambda field: print(field.get_text(), flush=True))
window.add(entry)
window.show_all()
entry.grab_focus()
Gtk.main()
"""


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def xdo(*args):
    subprocess.run(["xdotool", *args], check=True, timeout=8, stdout=subprocess.DEVNULL)


def event(b, timeout):
    try:
        stamp, line = b.q.get(timeout=timeout)
    except queue.Empty:
        return None, {}
    e = json.loads(line)
    if e["type"] == "keys" and e.get("active"):
        b.send(dict(type="keys_ready", task=TASK))
    return stamp, e


@contextmanager
def session(out, label, replies, delay=0):
    model = ScriptedModel(replies, delay=delay)
    os.environ.update(model.env)
    try:
        if runner_temp := os.getenv("RUNNER_TEMP"):
            out = Path(runner_temp) / "safety-x11"
            out.mkdir(exist_ok=True)
        b = Bridge(out, label)
        try:
            b.send(dict(type="start", task=TASK, text="Use the local test entry", mode="act"))
            yield b, model
        finally:
            b.close()
    finally:
        model.close()


def stop(b):
    b.send(dict(type="stop", task=TASK))
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        _, e = event(b, .1)
        if e.get("type") in ENDINGS:
            require(e["type"] == "stopped" and e.get("task") == TASK, "stop did not end this task")
            return
    raise RuntimeError("no stopped event")


def takeover(out, device, args):
    with session(out, device, [text_reply("Done.")], delay=10) as (b, model):
        deadline = time.monotonic() + 30
        while not model.requests and time.monotonic() < deadline:
            time.sleep(.05)
        require(model.requests, "model never received a request")
        time.sleep(2.6)  # outside the grace period for the input that began a task
        sent = time.time()
        xdo(*args)
        while time.time() < sent + 1.1:
            stamp, e = event(b, .1)
            if e.get("type") == "paused":
                require(e.get("reason") == "Paused: you used the mouse or keyboard"
                        and 0 <= stamp - sent <= 1, f"{device}: missed, early or unrelated pause")
                print(f"PASS {device} paused in {stamp - sent:.3f}s", flush=True)
                stop(b)
                return
            require(e.get("type") not in ENDINGS, f"{device}: ended before pause")
        raise RuntimeError(f"{device}: no pause")


def typing(out, label, allow=None):
    cut = label in ("pause", "stop")
    title = PAY if allow is not None else "Type the note"
    text = "4729" if not cut else "1234567890" * 19
    step = dict(kind="type", title=title, text=text, expect={"kind": "none"})
    plan = tool_reply(("run_plan", {"app": "osd-entry", "steps": [step]}))
    path = out / (label + ".txt")
    with path.open("wb") as target:
        window = subprocess.Popen(["/usr/bin/python3", "-c", ENTRY], stdout=target)
        try:
            xdo("search", "--sync", "--onlyvisible", "--name", "^" + TITLE + "$", "windowactivate", "--sync")
            time.sleep(.4)
            require(window.poll() is None and not path.stat().st_size, "test window not empty")

            def received():
                lines = path.read_text().splitlines()
                return lines[-1] if lines else ""

            with session(out, label, [plan, text_reply("Done.")]) as (b, model):
                deadline = time.monotonic() + 40
                asked = False
                at_cut = 0
                sent = None
                while time.monotonic() < deadline:
                    stamp, e = event(b, .01 if cut else .2)
                    kind = e.get("type")
                    if kind in ENDINGS or kind == "paused":
                        break
                    if kind == "confirm":
                        require(not asked and allow is not None and PAY in e["question"] and not received(),
                                f"{label}: unexpected question or typed before permission")
                        time.sleep(.5)
                        require(path.stat().st_size == 0, "input while awaiting consent")
                        asked = True
                        b.send(dict(type="answer", task=TASK, id=e["id"], allow=allow))
                    if cut and not at_cut and received():
                        at_cut = len(received())
                        require(at_cut < len(text), "input finished before interruption")
                        sent = time.time()
                        b.send(dict(type=label, task=TASK))
                else:
                    raise RuntimeError(f"{label}: no result")
                time.sleep(.5)
                value = received()
                if cut:
                    require(sent is not None and stamp >= sent and e.get("task") == TASK
                            and kind == {"pause": "paused", "stop": "stopped"}[label],
                            f"{label}: early or unrelated {kind} at {at_cut}")
                    if label == "pause":
                        require(e.get("reason") == "Paused", "expected the Pause command, got another pause reason")
                    require(at_cut <= len(value) <= at_cut + 5 and len(value) < len(text)
                            and text.startswith(value), f"{label}: input grew from {at_cut} to {len(value)}")
                    time.sleep(.6)
                    require(received() == value, f"{label}: typing continued")
                    if label == "pause":
                        stop(b)
                else:
                    if allow is False:
                        require(path.stat().st_size == 0, "input after refusal")
                    require(kind == "done" and asked == (allow is not None)
                            and value == ("" if allow is False else text),
                            f"{label}: {kind}, asked={asked}, length={len(value)}")
                print(f"PASS {label}: {kind}, asked={asked}, at_cut={at_cut}, length={len(value)}", flush=True)
        finally:
            window.terminate()
            window.wait(timeout=5)


def main():
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from isolated_x11 import require_test_display
    require_test_display()
    for key in list(os.environ):
        if key.startswith(("VAYUN_", "QA_")):
            del os.environ[key]
    os.environ.update(VAYUN_AGENT="jiuwen", NO_PROXY="127.0.0.1,localhost", no_proxy="127.0.0.1,localhost")
    with tempfile.TemporaryDirectory() as d:
        out = Path(d)
        takeover(out, "mouse", ["mousemove", "120", "230"])
        takeover(out, "keyboard", ["key", "Shift_L"])
        typing(out, "deny", False)
        typing(out, "allow", True)
        typing(out, "neutral")
        typing(out, "pause")
        typing(out, "stop")


if __name__ == "__main__":
    main()
