"""The multimodal brain (Qwen Omni decides, the agent's computer_use acts), against a fake wire: no network."""
import asyncio
import base64
import json
import struct
from pathlib import Path

import pytest
from openskydive_bridge.code_loop import clicks_repeatedly

from openskydive_bridge import live_brain, live_qwen
from openskydive_bridge.authorizer import INTERRUPTED
from openskydive_bridge.confirmation import STEERED_NOTE
from openskydive_bridge.id_ledger import RENUMBERED_SAID, STALE_IDS
from openskydive_bridge.openjiuwen_shapes import AgentFailed
from openskydive_bridge.scope import OneApp

from .driver_fixtures import CALCULATOR

SYSTEM = {"role": "system", "content": "You are the jiuwen agent (a long prompt the brain does not send)."}
TOOLS = [{"type": "function", "function": {"name": n, "description": "", "parameters": {"type": "object"}}}
         for n in ("computer_use", "run_plan")]
ENV = {"VAYUN_BRAIN": "qwen-omni", "DASHSCOPE_API_KEY": "k", "DASHSCOPE_REGION": "cn-beijing",
       "DASHSCOPE_WORKSPACE_ID": "ws-test"}


def png(w, h):
    raw = b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR" + struct.pack(">II", w, h) + b"\x08\x02\x00\x00\x00"
    return base64.b64encode(raw + b"\x00" * 32).decode()


def earlier(pic):
    """The window before a click changed it: a picture of the same size with other content."""
    return base64.b64encode(base64.b64decode(pic) + b"\x01").decode()


def act(i, name, **args):
    return {"id": f"c{i}", "name": name, "args": args}


class FakeWire:
    opened: list["FakeWire"] = []
    model, reopen_at, pictures_at = "a-live-model", live_brain.QwenWire.reopen_at, live_brain.QwenWire.pictures_at

    def __init__(self, replies):
        self.replies = replies
        self.sent: list[tuple] = []
        self.instructions = None
        self.tools = ()
        FakeWire.opened.append(self)

    async def open(self, instructions, tools):
        self.instructions, self.tools = instructions, tools

    async def text(self, text):
        self.sent.append(("text", text))

    async def output(self, call_id, text):
        self.sent.append(("output", call_id, text))

    async def picture(self, b64):
        self.sent.append(("picture", b64))

    async def reply(self, timeout):
        self.sent.append(("reply",))
        item = self.replies.pop(0)
        if isinstance(item, live_brain.Reply):
            return item
        return live_brain.Reply(calls=[dict(c, args=dict(c["args"])) for c in item], usd=0.001, input_tokens=1000)

    async def close(self):
        pass


def brain(replies, start=False, **env):
    FakeWire.opened = []
    return live_brain.LiveBrain({**ENV, **env}, wire=lambda: FakeWire(replies), start=start)


def ask(b, history):
    return asyncio.run(b.ask(history, TOOLS))


def result(call_id, text, picture=None):
    """The agent's history after running a call: its call, its result, and a read's picture as its own message."""
    out = [{"role": "assistant", "content": "", "tool_calls": [
        {"id": call_id, "type": "function", "function": {"name": "computer_use", "arguments": "{}"}}]},
        {"role": "tool", "tool_call_id": call_id, "content": text}]
    if picture:
        out.append({"role": "user", "content": [{"type": "text", "text": "Image loaded from mcp: Image 1.1"},
                                                {"type": "image_url", "image_url": {"url": "data:image/png;base64," + picture}}]})
    return out


def sent(i=0):
    return FakeWire.opened[i].sent


def test_the_model_gets_the_brains_own_prompt_and_actions_not_the_agents():
    b = brain([[act(1, "apps")]])
    reply = ask(b, [SYSTEM, {"role": "user", "content": "Add 2 and 3"}])
    wire = FakeWire.opened[0]
    assert wire.instructions == live_brain.BRAIN_PROMPT and "jiuwen" not in wire.instructions
    assert [t["name"] for t in wire.tools] == ["apps", "look", "open", "click", "type", "key", "drag", "scroll", "wait",
                                                "steps", "press", "finish"]
    assert sent() == [("text", "Add 2 and 3"), ("reply",)]
    assert reply.calls == [{"id": "c1", "name": "computer_use",
                            "args": {"title": "List the running apps", "code": "print(computer.list_apps())"}}]


def test_actions_become_computer_use_code_on_one_app_ending_with_a_read():
    pic = png(1001, 501)
    b = brain([[act(1, "look", app=2)], [act(2, "click", app=2, title="Tick the first row", at=[100, 500])],
               [act(3, "type", app=2, title="Type Ada", element=65, text='Ada "x"', replace=True, enter=True)],
               [act(4, "drag", app=2, title="Draw the box", **{"from": [0, 0], "to": [1000, 1000]})],
               [act(5, "scroll", app=2, title="Scroll down", direction="down", at=[500, 500], pages=3)],
               [act(6, "key", app=2, title="Press Enter", key="Return")]])
    history = [SYSTEM, {"role": "user", "content": "Do it"}]
    look = ask(b, history).calls[0]["args"]
    assert look == {"title": "Look at the window", "code": "app = computer.app(2)\napp.read(view=\"both\", full=True)"}
    history += result("c1", "Window 0 ... Tree: full", pic)
    click = ask(b, history).calls[0]["args"]
    assert click["title"] == "Tick the first row"
    assert click["code"] == ("app = computer.app(2)\napp.click(at=app.point((100, 250), window=0))\n"
                             "import time\ntime.sleep(0.5)\napp.read(view=\"both\", window=0)")
    history += result("c2", "ok", pic)
    typed = ask(b, history).calls[0]["args"]["code"]
    assert 'app.element(65).type_text("Ada \\"x\\"", replace=True)\napp.element(65).press_key("Return")' in typed
    history += result("c3", "ok", pic)
    assert "app.drag(app.point((0, 0), window=0), app.point((1000, 500), window=0), window=0)" in \
        ask(b, history).calls[0]["args"]["code"]
    history += result("c4", "ok", pic)
    assert 'app.scroll("down", at=app.point((500, 250), window=0), pages=0.6)' in ask(b, history).calls[0]["args"]["code"]
    history += result("c5", "ok", pic)
    assert 'app.press_key("Return")' in ask(b, history).calls[0]["args"]["code"]


def test_points_and_reads_name_the_window_the_apps_look_showed():
    # On Windows the driver numbers windows across the session: with three apps open, the calculator's one window
    # was "Window 1", and window=0 was refused ("window does not belong to this App's confirmed application").
    pic = png(1001, 501)
    b = brain([[act(1, "look", app=2)], [act(2, "click", app=2, title="Press 9", at=[100, 500])],
               [act(3, "look", app=3)], [act(4, "click", app=3, title="t", at=[0, 0])],
               [act(5, "click", app=2, title="Press 1", at=[0, 0])]])
    history = [SYSTEM, {"role": "user", "content": "Do it"}]
    ask(b, history)
    history += result("c1", 'Window 1: "Calculator", App: "win32calc"; computer.app(\'application:x\').read(window=1).', pic)
    click = ask(b, history).calls[0]["args"]["code"]
    assert click == ("app = computer.app(2)\napp.click(at=app.point((100, 250), window=1))\n"
                     "import time\ntime.sleep(0.5)\napp.read(view=\"both\", window=1)")
    history += result("c2", "ok", pic)
    ask(b, history)
    history += result("c3", 'Window 0, App: "notepad"; computer.app(\'application:y\').read(window=0).', pic)
    assert "window=0)" in ask(b, history).calls[0]["args"]["code"]
    history += result("c4", "ok", pic)
    assert "app.point((0, 0), window=1)" in ask(b, history).calls[0]["args"]["code"]


def test_an_app_that_is_not_running_is_started_by_its_name():
    # On Windows the driver's apps list has running apps only: with Calculator closed there was no number to name it
    # by, and "打开计算器" ended with nothing done. The driver starts an app it is given by name, as the agent's own
    # code does (computer.app("Notepad")): the brain can now ask for that.
    b = brain([[act(1, "open", app_name='Note"pad', title="打开记事本")], [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "打开记事本"}]
    opened = ask(b, history).calls[0]["args"]
    assert opened == {"title": "打开记事本", "code": 'app = computer.app("Note\\"pad")\napp.read(view="both")'}
    assert live_brain.ends_group("open", {"app_name": "Notepad"})
    assert any(t["name"] == "open" for t in live_brain.BRAIN_TOOLS)
    with pytest.raises(live_brain.Refused):
        live_brain.translate("open", {"app_name": "  "}, None)
    assert "open" in live_brain.NOT_RUNNING


LOOK_4 = "app = computer.app(4)\napp.read(view=\"both\", full=True)"


@pytest.mark.parametrize("window", [0, 1, 3])
def test_a_look_at_a_window_number_no_result_gave_is_made_without_it(window):
    # Windows, 2026-12-22: the model counted an app's windows itself, before any read of it. The driver refused all eight
    # looks ("window reference is unknown or belongs to an expired session") and the task failed.
    b = brain([[act(1, "look", app=4, window=window)]])
    assert ask(b, [SYSTEM, {"role": "user", "content": "x"}]).calls[0]["args"]["code"] == LOOK_4


def test_a_window_number_is_an_apps_own_and_ends_with_the_driver_session():
    b = brain([[act(1, "look", app=4)], [act(2, "look", app=4, window=2)], [act(3, "look", app=5, window=2)],
               [act(4, "look", app=4, window=2)], [act(5, "look", app=4)]])
    history = [SYSTEM, {"role": "user", "content": "x"}]
    ask(b, history)
    history += result("c1", 'Window 2: "Inbox" (not expanded); window=2\nWindow 1: "Mail", App: "Mail"\nImage: Window 1')
    assert "window=2, full=True" in ask(b, history).calls[0]["args"]["code"]
    history += result("c2", 'Window 2: "Inbox", App: "Mail"\nImage: Window 2')
    assert "window=" not in ask(b, history).calls[0]["args"]["code"]  # another app's number
    history += result("c3", f'Window 5: "Notes", App: "Notes"\n{live_brain.RENUMBERED_SAID}')
    calls = [ask(b, history).calls[0]]
    while calls[-1]["id"].startswith("osk_"):  # the apps and a look, which the brain makes after a reset
        history += result(calls[-1]["id"], "[app=4 'Mail' (running) · 1 window 'Mail']")
        calls.append(ask(b, history).calls[0])
    assert calls[-1]["args"]["code"] == LOOK_4  # the old session's number is gone, chosen or not


def test_the_start_looks_at_the_front_window_by_its_title_where_its_app_has_no_name():
    listing = ("[app=0 'vayun' (running) · 7 windows 'Vayun', 'Vayun ring',\n"
               " app=2 'Google Chrome' (running) · 1 window 'Gmail - Google Chrome',\n"
               " app=5 'Microsoft Edge' (running) · 1 window 'New tab - Microsoft\\u200b Edge']")
    for title, app in (("Gmail - Google Chrome", 2), ("New tab - Microsoft\u200b Edge", 5)):
        b = brain([], start=True)
        b.front_title = lambda title=title: title
        history = [SYSTEM, {"role": "user", "content": "x"}]
        history += result(ask(b, history).calls[0]["id"], listing)
        assert ask(b, history).calls[0]["args"]["code"] == f"app = computer.app({app})\napp.read(view=\"both\", full=True)"


def test_open_is_refused_for_an_app_already_running_with_a_window():
    # A second copy is what NOT_RUNNING guards against: naming a running app can start one (gnome-calculator).
    listing = ("[app=0 'portal' (running) · 0 windows,\n app=1 'gnome-calculator' (running) · 1 window 'Calculator',\n"
               " app=2 'win32calc' (running) · 1 window 'Untitled - Notepad']")
    b = brain([[act(1, "apps")], [act(2, "open", app_name="calculator", title="Open")],
               [act(3, "open", app_name="Notepad", title="Open")], [act(4, "open", app_name="Paint", title="Open")]])
    history = [SYSTEM, {"role": "user", "content": "Open the calculator"}]
    ask(b, history)
    history += result("c1", listing)
    reply = ask(b, history)  # each refusal goes back to the model in the same turn
    assert ("output", "c2", live_brain.ALREADY_RUNNING.format(name="calculator", app=1)) in sent()
    assert ("output", "c3", live_brain.ALREADY_RUNNING.format(name="Notepad", app=2)) in sent()
    assert reply.calls[0]["args"]["code"] == 'app = computer.app("Paint")\napp.read(view="both")'


def test_results_go_back_as_outputs_with_the_picture_and_the_drivers_coding_advice_left_out():
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="t", element=3)]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    ask(b, history + result("c1", "Window 0\nApp click: computer.app(...).click(at=p)\n3 button Save", pic))
    assert sent()[2:] == [("output", "c1", "Window 0\n3 button Save"), ("picture", pic), ("reply",)]


def test_pointing_needs_a_picture_of_that_app_and_a_target():
    b = brain([[act(1, "click", app=1, title="t", at=[5, 5])], [act(2, "click", app=1, title="t")],
               [act(3, "look", app=1)]])
    reply = ask(b, [SYSTEM, {"role": "user", "content": "Go"}])
    assert ("output", "c1", live_brain.NO_PICTURE) in sent() and ("output", "c2", live_brain.NO_TARGET) in sent()
    assert reply.calls[0]["id"] == "c3"


def test_a_magnified_crop_is_not_what_points_are_measured_on():
    b = brain([[act(1, "look", app=1)], [act(2, "look", app=1)], [act(3, "click", app=1, title="t", at=[500, 500])]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "Window 0", png(1001, 501))
    ask(b, history)
    history += result("c2", "Point preview (5, 5). This is a 3x magnified crop.") + [
        {"role": "user", "content": [{"type": "text", "text": "Image loaded from mcp: Point preview, 3x magnified crop"},
                                     {"type": "image_url", "image_url": {"url": "data:image/png;base64," + png(201, 201)}}]}]
    assert "(500, 250)" in ask(b, history).calls[0]["args"]["code"]


def test_words_without_a_call_are_nudged_then_finish_gives_the_answer():
    b = brain([live_brain.Reply(text="I will do it", input_tokens=10), [act(1, "finish", answer="Done: 5")]])
    reply = ask(b, [SYSTEM, {"role": "user", "content": "Task"}])
    assert ("text", live_brain.NUDGE) in sent()
    assert reply.calls == [] and reply.text == "Done: 5"


@pytest.mark.parametrize("after_look", [False, True])
def test_finish_alongside_an_action_waits_for_the_result(after_look):
    click = act(1, "click", app=1, title="Save", element=3)
    finish = act(2, "finish", answer="Already saved")
    mixed = [finish, click] if after_look else [click, finish]
    replies = [[act(0, "look", app=1)]] if after_look else []
    b = brain(replies + [mixed, [act(3, "finish", answer="Check")], [act(4, "finish", answer="Saved")]])
    history = [SYSTEM, {"role": "user", "content": "Save the file"}]
    if after_look:
        ask(b, history)
        history += result("c0", "3 button Save", png(50, 30))
    reply = ask(b, history)
    assert not reply.text
    assert [(c["id"], c["name"]) for c in reply.calls] == [("c1", "computer_use")]
    assert ".click(" in reply.calls[0]["args"]["code"]
    assert ("output", "c2", live_brain.FINISH_LATER) not in sent()  # answered once the action's result is in
    pic = png(60, 40)
    reply = ask(b, history + result("c1", "Saved to disk", pic))
    assert sent()[-4:] == [("output", "c1", "Saved to disk"), ("output", "c2", live_brain.FINISH_LATER),
                           ("picture", pic), ("reply",)]
    assert reply.text == "Check"  # no list was scrolled: no question about its end


def test_finish_cannot_hide_a_refused_action():
    b = brain([[act(1, "click", app=1, title="Save"), act(2, "finish", answer="Saved")],
               [act(3, "look", app=1)]])
    reply = ask(b, [SYSTEM, {"role": "user", "content": "Save the file"}])
    assert ("output", "c1", live_brain.NO_TARGET) in sent()
    assert not reply.text and reply.calls[0]["id"] == "c3"


def test_after_finish_a_follow_up_answers_the_finish_call_first():
    b = brain([[act(1, "finish", answer="Done")], [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    ask(b, history + [{"role": "assistant", "content": "Done"}, {"role": "user", "content": "Now 4+4"}])
    assert sent()[2:] == [("output", "c1", "Finished."), ("text", "Now 4+4"), ("reply",)]


@pytest.mark.parametrize("reopen", [False, True])
def test_steering_keeps_the_goal_and_progress_with_the_new_colour(reopen):
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="选蓝色", element=3)]])
    goal = "用红色画框并保存"
    change = "换成屏幕上方那个蓝色的圆点"
    history = [SYSTEM, {"role": "user", "content": preamble_act() + goal}]
    ask(b, history)
    if reopen:
        asyncio.run(b.close())
    pic = png(30, 20)
    history += result("c1", "3 button Blue", pic)
    history.append({"role": "user", "content": "[STEERING] " + change})
    ask(b, history)
    events = sent(-1)
    update = next(e[1] for e in events if e[0] == "text" and change in e[1])
    assert goal in update and "Give each computer_use" not in update
    assert events.index(("picture", pic)) < events.index(("text", update))
    assert any("3 button Blue" in e[-1] for e in events)
    assert history[-1]["content"] == "[STEERING] " + change


def test_a_late_change_supersedes_finish_and_keeps_the_current_goal():
    b = brain([[act(1, "finish", answer="Done")], [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Draw a box and save it"}]
    ask(b, history)
    ask(b, history + [{"role": "assistant", "content": "Done"},
                      {"role": "user", "content": "[STEERING] Use blue"}])
    assert sent()[2][:2] == ("output", "c1") and sent()[2][2] != "Finished."
    assert "Draw a box and save it" in sent()[3][1] and "Use blue" in sent()[3][1]


def test_a_rewritten_history_reopens_from_a_record_with_the_last_picture():
    b = brain([[act(1, "look", app=1)], [act(9, "apps")]])
    ask(b, [SYSTEM, {"role": "user", "content": "The task"}])
    pic = png(10, 10)
    ask(b, [SYSTEM, {"role": "user", "content": "The task (compressed)"}, *result("c1", "tree", pic)])
    assert len(FakeWire.opened) == 2
    s = sent(1)
    assert s[0][0] == "text" and s[0][1].startswith(live_brain.EARLIER) and "[you: look]" in s[0][1]
    assert s[1] == ("picture", pic) and s[2] == ("text", live_brain.CONTINUE)


def test_a_grown_context_or_too_many_pictures_reopens():
    b = brain([live_brain.Reply(calls=[act(1, "apps")], input_tokens=live_brain.QwenWire.reopen_at + 1),
               live_brain.Reply(text="Done: listed apps"), [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    ask(b, history + result("c1", "apps"))
    assert len(FakeWire.opened) == 2
    replies = [[act(i, "look", app=1)] for i in range(1, 9)]
    replies.insert(live_brain.QwenWire.pictures_at + 1, live_brain.Reply(text="note"))
    b = brain(replies)
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    for i in range(1, live_brain.QwenWire.pictures_at + 2):
        history += result(f"c{i}", "w", png(10, 10))
        ask(b, history)
    assert len(FakeWire.opened) == 2


def test_the_spend_cap_stops_the_next_call():
    b = brain([live_brain.Reply(calls=[act(1, "apps")], usd=0.6, input_tokens=5)], VAYUN_BRAIN_CAP_USD="0.5")
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    with pytest.raises(live_brain.SpendCapped):
        ask(b, history + result("c1", "apps"))


def test_the_log_has_no_text(tmp_path):
    log = tmp_path / "brain.jsonl"
    b = brain([[act(1, "type", app=1, title="secret title", text="secret")]], VAYUN_BRAIN_LOG=str(log))
    ask(b, [SYSTEM, {"role": "user", "content": "secret task"}])
    assert "secret" not in log.read_text()


def test_choice_and_relay_address_are_checked():
    assert live_brain.chosen({}) is None and live_brain.model_name({}) is None
    assert live_brain.chosen({"VAYUN_BRAIN": " Qwen-Omni "}) == live_brain.QWEN_OMNI
    assert live_brain.chosen({"VAYUN_BRAIN": "gemini-live"}) == live_brain.GEMINI_LIVE
    with pytest.raises(ValueError, match="'gemini' is not a brain: set it to 'qwen-omni' or 'gemini-live' or 'qwen4-local', or leave it"):
        live_brain.chosen({"VAYUN_BRAIN": "gemini"})
    assert live_qwen.address({"VAYUN_QWEN_URL": "ws://127.0.0.1:18521/api-ws/v1/realtime?model=m"})
    with pytest.raises(ValueError):
        live_qwen.address({"VAYUN_QWEN_URL": "wss://example.com/api-ws/v1/realtime?model=m"})


def test_picture_size_reads_png_and_jpeg_headers():
    assert live_brain.picture_size(png(1344, 938)) == (1344, 938)
    jpeg = b"\xff\xd8" + b"\xff\xe0" + struct.pack(">H", 4) + b"\x00\x00" + b"\xff\xc0" + struct.pack(">HBHH", 17, 8, 720, 1024)
    assert live_brain.picture_size(base64.b64encode(jpeg + b"\x00" * 20).decode()) == (1024, 720)


def test_a_tree_is_slimmed_for_the_model_its_numbers_kept():
    tree = ("0 window Page, Value: ￼, Secondary Actions: doDefault, showContextMenu\n"
            "\t1 button (hidden) Close, Value: \"\", Secondary Actions: showContextMenu\n"
            "\t\t2 static text (hidden) x\n"
            "\t3 button Save, Secondary Actions: showContextMenu\n"
            "\t\tToolbar: 4 toolbar (hidden) Value: ￼\n"
            "\t\t\t5 button (hidden) Back\n"
            "\t6 text field Name, Value: \"Ada\"")
    assert live_brain.slim(tree).splitlines() == ["0 window Page", "\t3 button Save", "\t6 text field Name, Value: \"Ada\""]


def test_the_agent_must_offer_computer_use():
    b = brain([])
    with pytest.raises(RuntimeError):
        asyncio.run(b.ask([SYSTEM, {"role": "user", "content": "x"}], [TOOLS[1]]))


def test_brain_client_hands_the_agent_computer_use_calls():
    pytest.importorskip("openjiuwen")
    b = brain([[act(1, "apps")]])
    client = live_brain.BrainClient(b)
    msg = asyncio.run(client.invoke([{"role": "system", "content": "S"}, {"role": "user", "content": "T"}], tools=TOOLS))
    assert msg.tool_calls[0].name == "computer_use"
    assert json.loads(msg.tool_calls[0].arguments)["code"] == "print(computer.list_apps())"


def test_an_app_without_a_window_is_refused_once_then_allowed():
    listing = ("[app=0 'portal' (running) · 0 windows,\n app=1 'gnome-calculator' (running) · 1 window 'Calculator',\n"
               " app=2 'Calculator']")
    b = brain([[act(1, "apps")], [act(2, "look", app=2)], [act(3, "look", app=1)], [act(4, "look", app=2)]])
    history = [SYSTEM, {"role": "user", "content": "Use the calculator"}]
    ask(b, history)
    history += result("c1", listing)
    reply = ask(b, history)
    assert ("output", "c2", live_brain.NOT_RUNNING.format(app=2)) in sent() and "computer.app(1)" in reply.calls[0]["args"]["code"]
    history += result("c3", "w", png(10, 10))
    assert "computer.app(2)" in ask(b, history).calls[0]["args"]["code"]


def test_the_drivers_unconfirmed_paragraph_is_shortened():
    text = "OUTCOME: unconfirmed - the input may already have been delivered; never repeat.\n\nWindow 0: x"
    assert live_brain.slim(text).splitlines()[0] == "Sent. The picture below shows the window after it."


def test_a_record_shows_the_models_own_points_not_the_pixels_they_became():
    pic = png(1001, 501)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Tick", at=[100, 500])], [act(3, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    history += result("c1", "w", pic)
    code = ask(b, history).calls[0]["args"]["code"]
    history += [{"role": "assistant", "content": "", "tool_calls": [{"id": "c2", "type": "function", "function": {
        "name": "computer_use", "arguments": json.dumps({"title": "Tick", "code": code})}}]},
        {"role": "tool", "tool_call_id": "c2", "content": "ok"}]
    ask(b, [SYSTEM, {"role": "user", "content": "Task (compressed)"}] + history[2:])
    record = sent(1)[0][1]
    assert '"at": [100, 500]' in record and "(100, 250)" not in record


def test_before_reopening_the_model_writes_a_note_that_the_new_connection_gets():
    pic = png(10, 10)
    b = brain([live_brain.Reply(calls=[act(1, "look", app=1)], input_tokens=live_brain.QwenWire.reopen_at + 1),
               live_brain.Reply(text="Ticked rows 1-6; rows below remain."), [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": preamble_act() + "Tick the unread rows"}]
    ask(b, history)
    assert sent(0)[0] == ("text", "Tick the unread rows")
    ask(b, history + result("c1", "w", pic))
    old = sent(0)
    assert ("output", "c1", "w") in old and ("picture", pic) in old and ("text", live_brain.NOTE) in old
    record = sent(1)[0][1]
    assert live_brain.YOUR_NOTE in record and "Ticked rows 1-6" in record and "Give each computer_use" not in record


def test_a_reopened_connection_gets_the_stored_numbered_tree():
    # The driver gives later reads of a window in its session as what changed ("Tree: unchanged": no element numbers).
    # A new connection starts from a record whose last read is such a one: it gets the app's stored whole tree, once.
    pic, other = png(10, 10), png(10, 11)
    whole = 'Window 0: "Calculator"\nTree: full\n38 button 2\n44 button 3'
    unchanged = 'Action [dispatched]: #1 Window 0 / Element 38 / click.\nWindow 0: "Calculator"\nTree: unchanged'
    b = brain([[act(1, "look", app=1)],
               live_brain.Reply(calls=[act(2, "click", app=1, title="2", element=38)],
                                input_tokens=live_brain.QwenWire.reopen_at + 1),
               live_brain.Reply(text="Pressed 2."), [act(3, "click", app=1, title="3", element=44)],
               [act(4, "click", app=1, title="2", element=38)]])
    history = [SYSTEM, {"role": "user", "content": "23"}]
    ask(b, history)
    history += result("c1", whole, pic)
    ask(b, history)
    history += result("c2", unchanged, other)
    assert ask(b, history).calls[0]["id"] == "c3"  # on a new connection, from a record
    stored = [s[1] for s in sent(1) if s[0] == "text" and s[1].startswith(live_brain.STORED_TREE.format(app=1))]
    assert len(stored) == 1 and "38 button 2" in stored[0] and "44 button 3" in stored[0]
    assert not any(s[0] == "text" and s[1].startswith(live_brain.STORED_TREE[:30]) for s in sent(0))  # read it itself
    history += result("c3", unchanged, pic)
    ask(b, history)
    assert sum(1 for s in sent(1) if s[0] == "text" and s[1].startswith(live_brain.STORED_TREE.format(app=1))) == 1


def preamble_act():
    from openskydive_bridge import preamble
    return preamble.mode_preamble("act") + "\n\n"


def test_a_finish_after_a_scroll_is_asked_once_whether_the_list_ended():
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], [act(2, "scroll", app=1, title="Down", direction="down")],
               [act(3, "finish", answer="early")], [act(4, "finish", answer="Done")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    reply = ask(b, history + result("c2", "w", png(10, 11)))
    assert ("output", "c3", live_brain.ENDS) in sent() and reply.text == "Done"


def test_a_finish_without_a_scroll_or_after_the_lists_end_is_not_asked():
    b = brain([[act(1, "apps")], [act(2, "finish", answer="Done")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    assert ask(b, history + result("c1", "apps")).text == "Done"
    assert not any(s[0] == "output" and s[2] == live_brain.ENDS for s in sent())
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], [act(2, "scroll", app=1, title="Down", direction="down")],
               [act(3, "finish", answer="Done")]])
    ask(b, history)
    history2 = history + result("c1", "w", pic)
    ask(b, history2)
    assert ask(b, history2 + result("c2", "w", pic)).text == "Done"  # the unmoved picture showed the end


def test_a_scroll_that_moves_nothing_is_said_to_be_the_end():
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], [act(2, "scroll", app=1, title="Down", direction="down")], [act(3, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    ask(b, history + result("c2", "w", pic))
    assert sent()[-2:] == [("text", live_brain.UNMOVED), ("reply",)]


DONE = "OUTCOME: unconfirmed - may have been delivered.\n\nAction [dispatched]: #1 Window 0 / Element 3 / click."


def test_the_start_lists_the_apps_and_looks_at_the_one_window_without_a_model_call():
    listing = "[app=0 'portal' (running) · 0 windows,\n app=1 'gnome-calculator' (running) · 1 window 'Calculator']"
    pic = png(100, 50)
    b = brain([[act(1, "click", app=1, title="Press 1", element=3)]], start=True)
    history = [SYSTEM, {"role": "user", "content": "Add 2 and 3"}]
    first = ask(b, history).calls[0]
    assert first["args"]["code"] == "print(computer.list_apps())"
    history += result(first["id"], listing)
    second = ask(b, history).calls[0]
    assert second["args"]["code"] == "app = computer.app(1)\napp.read(view=\"both\", full=True)"
    history += result(second["id"], "Window 0\n3 button 1", pic)
    reply = ask(b, history)
    assert b.calls == 1 and b.handed == 2 and "computer.app(1)" in reply.calls[0]["args"]["code"]
    s = sent()
    assert s[0] == ("text", "Add 2 and 3")
    assert s[1][0] == "text" and s[1][1].startswith(live_brain.GIVEN["apps"]) and "gnome-calculator" in s[1][1]
    assert s[2] == ("text", live_brain.GIVEN["look"].format(app=1) + "\nWindow 0\n3 button 1")
    assert s[3] == ("picture", pic) and s[4] == ("reply",)
    assert not any(x[0] == "output" for x in s)


def test_the_start_leaves_the_choice_to_the_model_when_two_apps_have_windows():
    listing = "[app=1 'a' (running) · 1 window 'A',\n app=2 'b' (running) · 1 window 'B']"
    b = brain([[act(1, "look", app=2)]], start=True)
    history = [SYSTEM, {"role": "user", "content": "Use B"}]
    first = ask(b, history).calls[0]
    reply = ask(b, history + result(first["id"], listing))
    assert b.calls == 1 and reply.calls[0]["id"] == "c1"


def test_a_title_that_sends_ends_a_group():
    assert live_brain.ends_group("click", {"title": "Submit the form"})
    assert live_brain.ends_group("click", {"title": "Delete 旧草稿"})
    assert not live_brain.ends_group("click", {"title": "Press 7"})
    assert not live_brain.ends_group("key", {"key": "7"}) and live_brain.ends_group("key", {"key": "ctrl+a"})
    assert live_brain.ends_group("type", {"text": "x", "enter": True}) and live_brain.ends_group("scroll", {})


def test_went_through_needs_the_drivers_word():
    assert live_brain.went_through(DONE)
    assert not live_brain.went_through("ComputerUseError: window reference is unknown")
    assert not live_brain.went_through("Not run: the user chose Skip.")
    assert not live_brain.went_through("Stopped: the user paused the task. Action [dispatched]")


def test_pictures_can_be_sent_smaller_as_jpeg_while_points_use_the_drivers_size():
    pil = pytest.importorskip("PIL.Image")
    import io
    buf = io.BytesIO()
    pil.new("RGB", (2000, 1000), "white").save(buf, "PNG")
    big = base64.b64encode(buf.getvalue()).decode()
    small = live_brain.cheaper(big, 1000)
    assert live_brain.picture_size(small) == (1000, 500) and base64.b64decode(small)[:2] == b"\xff\xd8"
    assert live_brain.cheaper(big, 0) == big and live_brain.cheaper("not a picture", 1000) == "not a picture"
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="t", at=[500, 500])]],
              VAYUN_BRAIN_PICTURE_MAX="1000")
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    code = ask(b, history + result("c1", "w", big)).calls[0]["args"]["code"]
    assert "(1000, 500)" in code  # 0-1000 grid on the driver's 2000x1000 picture
    assert live_brain.picture_size([x for x in sent() if x[0] == "picture"][0][1]) == (1000, 500)


def test_a_picture_too_big_for_the_realtime_server_is_sent_smaller():
    # The server closes the connection (1000) on a picture of about 256 KB base64 or more (Windows server,
    # 2026-12-21: 240 KB answered, 318 KB closed); a 1920x1080 window as PNG is often 1 MB.
    pil = pytest.importorskip("PIL.Image")
    import io
    import random
    rnd = random.Random(7)
    buf = io.BytesIO()
    pil.frombytes("RGB", (900, 700), bytes(rnd.getrandbits(8) for _ in range(900 * 700 * 3))).save(buf, "PNG")
    big = base64.b64encode(buf.getvalue()).decode()
    assert len(big) > live_brain.PICTURE_B64_MAX
    fitted = live_brain.within_limit(big)
    assert len(fitted) <= live_brain.PICTURE_B64_MAX and base64.b64decode(fitted)[:2] == b"\xff\xd8"
    w, h = live_brain.picture_size(fitted)
    assert abs(w / h - 900 / 700) < 0.02
    small = io.BytesIO()
    pil.new("RGB", (300, 200), "white").save(small, "PNG")
    tiny = base64.b64encode(small.getvalue()).decode()
    assert live_brain.within_limit(tiny) == tiny and live_brain.within_limit("not a picture") == "not a picture"
    b = brain([[act(1, "look", app=1)], [act(2, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    ask(b, history + result("c1", "w", big))
    assert all(len(x[1]) <= live_brain.PICTURE_B64_MAX for x in sent() if x[0] == "picture")


def steps(i, app, *actions):
    return {"id": f"c{i}", "name": "steps", "args": {"app": app, "actions": list(actions)}}


def test_a_steps_call_takes_only_actions_on_its_app():
    b = brain([[act(1, "look", app=1)], [steps(2, 1, {"do": "look", "title": "x"})], [act(3, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    assert ask(b, history + result("c1", "w", png(10, 10))).calls[0]["id"] == "c3"
    assert any(x[0] == "output" and x[1] == "c2" and x[2].startswith("Not run: steps takes") for x in sent())


def test_several_actions_in_one_reply_run_as_one_call_with_their_titles_and_one_picture():
    pic, older = png(1001, 501), png(1001, 502)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Press 1", element=36), act(3, "click", app=1, title="Press 2", element=38),
                act(4, "click", app=1, title="Press =", at=[500, 500])],
               [act(5, "finish", answer="12")]])
    history = [SYSTEM, {"role": "user", "content": "Type 12"}]
    ask(b, history)
    history += result("c1", "w", earlier(pic))
    calls = ask(b, history).calls
    assert calls == [{"id": "c2~g", "name": "computer_use", "args": {
        "title": "Press 1; Press 2; Press =",
        "code": "app = computer.app(1)\nimport time\napp.element(36).click()\napp.element(38).click()\n"
                "time.sleep(0.25)\napp.click(at=app.point((500, 250), window=0))\n" + live_brain.AFTER}}]
    history += result("c2~g", DONE) + [{"role": "user", "content": [
        {"type": "text", "text": "Image loaded from mcp: Image 1.1"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64," + older}},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64," + pic}}]}]
    assert ask(b, history).text == "12" and b.calls == 3
    s = sent()
    tail = s[s.index(("reply",), 3) + 1:]
    assert tail[:4] == [("output", "c2", live_brain.GROUP_DONE), ("output", "c3", live_brain.GROUP_DONE),
                        ("output", "c4", live_brain.slim(DONE)), ("picture", pic)]
    assert ("picture", older) not in s


def test_a_group_ends_at_an_action_that_changes_the_picture_and_finish_waits():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [act(2, "type", app=1, title="Type the name", element=5, text="Ada"),
                act(3, "key", app=1, title="Press Enter", key="Return"),
                act(4, "click", app=1, title="Tick", at=[10, 10]), act(5, "finish", answer="done")],
               [act(6, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Fill"}]
    ask(b, history)
    history += result("c1", "w", pic)
    call = ask(b, history).calls[0]
    assert call["id"] == "c2~g" and call["args"]["code"].count("app = computer.app(1)") == 1
    assert 'type_text("Ada")\napp.press_key("Return")' in call["args"]["code"]
    history += result("c2~g", DONE, pic)
    ask(b, history)
    s = sent()
    assert ("output", "c4", live_brain.AFTER_CHANGE.format(title="Press Enter")) in s
    assert ("output", "c5", live_brain.FINISH_LATER) in s


def test_a_step_that_submits_is_held_for_a_call_of_its_own_aimed_at_the_new_picture():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Tick A", element=1), act(3, "click", app=1, title="Tick B", element=2),
                act(4, "click", app=1, title="Submit the form", element=3)],
               [act(5, "click", app=1, title="Submit the form", element=3)],
               [act(6, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    first = ask(b, history).calls
    assert [c["id"] for c in first] == ["c2~g"] and first[0]["args"]["title"] == "Tick A; Tick B"
    assert "Submit" not in first[0]["args"]["code"] and "app.read(" in first[0]["args"]["code"]
    history += result("c2~g", DONE, png(100, 101))
    second = ask(b, history).calls
    assert second[0]["id"] == "c5" and second[0]["args"]["title"] == "Submit the form" and b.calls == 3
    history += result("c5", "Not run: the user chose Skip. Do something else, or finish.")
    assert ask(b, history).calls[0]["id"] == "c6"
    s = sent()
    assert ("output", "c3", live_brain.slim(DONE)) in s and ("output", "c4", live_brain.ASK_LATER) in s
    assert ("picture", png(100, 101)) in s
    assert ("output", "c5", "Not run: the user chose Skip. Do something else, or finish.") in s


def test_a_step_the_gate_asks_about_is_never_batched_whatever_its_first_word_or_the_titles_length():
    pic = png(1000, 1000)
    long = "x" * 119
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title=long, at=[10, 10]), act(3, "click", app=1, title=long, at=[20, 10]),
                act(4, "click", app=1, title=long, at=[30, 10]), act(5, "click", app=1, title=long, at=[40, 10]),
                act(6, "click", app=1, title="Click the Send button", at=[50, 10])],
               [act(7, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    call = ask(b, history).calls[0]
    assert "Send" not in call["args"]["title"] and call["args"]["title"].count(long) == 4
    assert "(50, 10)" not in call["args"]["code"]
    history += result(call["id"], DONE, pic)
    ask(b, history)
    assert ("output", "c6", live_brain.ASK_LATER) in sent()


def test_a_long_group_is_cut_into_calls_of_a_few_actions():
    pic = png(1000, 1000)
    keys = [{"do": "click", "title": f"Press {i}", "element": i} for i in range(1, 11)]
    b = brain([[act(1, "look", app=1)], [steps(2, 1, *keys)], [act(3, "finish", answer="ok")]])
    history = [SYSTEM, {"role": "user", "content": "Type"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ids = []
    for _ in range(3):
        call = ask(b, history).calls[0]
        ids.append(call["id"])
        assert call["args"]["code"].count(".click()") <= live_brain.FUSE_MOST
        history += result(call["id"], DONE, pic)
    assert ids == ["c2~1~g", "c2~5~g", "c2~9~g"] and b.calls == 2
    assert ask(b, history).text == "ok"
    assert sent().count(("picture", pic)) == 2


def test_a_refused_group_call_says_so_and_what_comes_after_it_does_not_run():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Tick A", element=1), act(3, "click", app=1, title="Tick B", element=2),
                act(4, "click", app=1, title="Delete them", element=3)],
               [act(5, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2~g", "Not run: the user chose Skip. Do something else, or finish.")
    assert ask(b, history).calls[0]["id"] == "c5"
    s = sent()
    assert ("output", "c2", live_brain.FUSED_FAILED) in s
    assert ("output", "c3", "Not run: the user chose Skip. Do something else, or finish.") in s
    assert ("output", "c4", live_brain.ASK_LATER) in s


def test_a_new_instruction_stops_a_group():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="A", element=1), act(3, "click", app=1, title="Send it", element=2)],
               [act(4, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    assert ask(b, history).calls[0]["id"] == "c2"
    history += result("c2", DONE) + [{"role": "user", "content": "Stop that, do X"}]
    assert ask(b, history).calls[0]["id"] == "c4"
    assert ("output", "c3", live_brain.ASK_LATER) in sent() and ("text", "Stop that, do X") in sent()


def test_a_steps_call_is_one_call_answered_once_with_a_line_per_action():
    pic = png(1001, 501)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "click", "title": "Press 1", "element": 36},
                      {"do": "click", "title": "Press 2", "element": 38},
                      {"do": "click", "title": "Press =", "at": [500, 500]})],
               [act(3, "finish", answer="12")]])
    history = [SYSTEM, {"role": "user", "content": "Type 12"}]
    ask(b, history)
    history += result("c1", "w", earlier(pic))
    call = ask(b, history).calls[0]
    assert call["id"] == "c2~1~g" and call["args"]["title"] == "Press 1; Press 2; Press ="
    history += result(call["id"], DONE, pic)
    assert ask(b, history).text == "12"
    outs = [x for x in sent() if x[0] == "output"]
    assert outs == [("output", "c1", "w"), ("output", "c2", "1. Press 1: done.\n2. Press 2: done.\n3. Press =: "
                                            + live_brain.slim(DONE))]
    assert [v[1] for v in sent() if v[0] == "picture"] == [earlier(pic), pic]


def test_a_steps_call_stops_at_enter_and_at_a_failure_and_says_which_did_not_run():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "type", "title": "Type Ada", "element": 5, "text": "Ada"},
                      {"do": "key", "title": "Press Enter", "key": "Return"},
                      {"do": "click", "title": "Tick", "at": [10, 10]})],
               [steps(3, 1, {"do": "click", "title": "A", "element": 1}, {"do": "click", "title": "B", "element": 2},
                      {"do": "click", "title": "Submit", "element": 3})],
               [act(4, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Fill"}]
    ask(b, history)
    history += result("c1", "w", pic)
    assert ask(b, history).calls[0]["id"] == "c2~1~g"
    history += result("c2~1~g", DONE, pic)
    assert ask(b, history).calls[0]["id"] == "c3~1~g"
    history += result("c3~1~g", "ComputerUseError: element 2 is gone")
    assert ask(b, history).calls[0]["id"] == "c4"
    outs = {x[1]: x[2] for x in sent() if x[0] == "output"}
    assert outs["c2"].splitlines()[0] == "1. Type Ada: done."
    assert outs["c2"].splitlines()[-1] == "3. Tick: " + live_brain.AFTER_CHANGE.format(title="Press Enter")
    assert outs["c3"].splitlines() == ["1. A: " + live_brain.FUSED_FAILED, "2. B: ComputerUseError: element 2 is gone",
                                       "3. Submit: " + live_brain.ASK_LATER]


def test_an_archive_after_picking_rows_before_any_scroll_is_sent_back_once():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "click", "title": "Tick row 1", "at": [10, 10]},
                      {"do": "click", "title": "Tick row 2", "at": [10, 20]})],
               [act(3, "click", app=1, title="归档所选", at=[50, 5])],
               [act(4, "scroll", app=1, title="Scroll down", direction="down")]])
    history = [SYSTEM, {"role": "user", "content": "Archive the unread"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2~1~g", DONE + "\n1 scroll area", pic)
    assert ask(b, history).calls[0]["id"] == "c4"
    assert ("output", "c3", live_brain.NOT_SCROLLED) in sent()


def test_a_save_after_picking_is_not_sent_back():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "click", "title": "Pick red", "at": [10, 10]},
                      {"do": "click", "title": "Pick the tool", "at": [10, 20]})],
               [act(3, "click", app=1, title="Save the board", at=[50, 5])]])
    history = [SYSTEM, {"role": "user", "content": "Draw"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2~1~g", DONE, pic)
    assert ask(b, history).calls[0]["id"] == "c3"


def test_a_final_answer_that_says_the_result_is_off_is_sent_back_once():
    b = brain([[act(1, "apps")], [act(2, "finish", answer="12 times 7 is 84, but the display reads 91")],
               [act(3, "finish", answer="Still 91: the key does not work")]])
    history = [SYSTEM, {"role": "user", "content": "12*7"}]
    ask(b, history)
    reply = ask(b, history + result("c1", "apps"))
    assert ("output", "c2", live_brain.OFF) in sent() and reply.text == "Still 91: the key does not work"
    b = brain([[act(1, "apps")], [act(2, "finish", answer="已归档 14 项，已读工单未被勾选")]])
    ask(b, history)
    assert ask(b, history + result("c1", "apps")).text.startswith("已归档")


class ConnectionClosedOK(Exception):
    pass


@pytest.mark.parametrize("failure", [ConnectionClosedOK("received 1000 (OK)"), TimeoutError()])
def test_a_connection_the_server_closes_or_a_reply_that_never_came_is_opened_again_from_a_record_once(failure):
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], failure, [act(2, "apps")]])
    real = FakeWire.reply

    async def reply(self, timeout):
        if self.replies and isinstance(self.replies[0], Exception):
            self.sent.append(("reply",))
            raise self.replies.pop(0)
        return await real(self, timeout)

    FakeWire.reply = reply
    try:
        history = [SYSTEM, {"role": "user", "content": "Task"}]
        ask(b, history)
        assert ask(b, history + result("c1", "w", pic)).calls[0]["id"] == "c2"
    finally:
        FakeWire.reply = real
    assert len(FakeWire.opened) == 2
    assert sent(1)[0][1].startswith(live_brain.EARLIER) and ("picture", pic) in sent(1)


def test_an_action_that_just_failed_is_not_run_again_unchanged():
    pic = png(100, 100)
    drag = {"from": [370, 998], "to": [780, 999]}
    b = brain([[act(1, "look", app=1)], [act(2, "drag", app=1, title="Draw", **drag)],
               [act(3, "drag", app=1, title="Draw it", **drag)], [act(4, "drag", app=1, title="Draw", **{
                   "from": [370, 600], "to": [780, 800]})]])
    history = [SYSTEM, {"role": "user", "content": "Draw"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2", "ComputerUseError: coordinates are in the screenshot ruler margin\nEffect: none")
    assert ask(b, history).calls[0]["id"] == "c4"
    assert ("output", "c3", live_brain.REPEATED.format(
        error="ComputerUseError: coordinates are in the screenshot ruler margin")) in sent()


def test_a_click_at_a_point_that_changes_nothing_is_said_so():
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Tick", at=[300, 500])],
               [act(3, "click", app=1, title="Tick", element=4)], [act(4, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2", DONE, pic)
    ask(b, history)
    assert sent()[-2:] == [("text", live_brain.NO_EFFECT), ("reply",)]
    history += result("c3", DONE, pic)
    ask(b, history)
    assert sent().count(("text", live_brain.NO_EFFECT)) == 1  # an element click is not judged by pixels


def test_a_click_that_changes_nothing_is_told_where_earlier_clicks_worked():
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Tick row 1", at=[140, 300])],
               [act(3, "click", app=1, title="Tick row 2", at=[190, 340])], [act(4, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Task"}]
    ask(b, history)
    history += result("c1", "w", png(10, 10))
    ask(b, history)
    history += result("c2", DONE, png(10, 11))
    ask(b, history)
    history += result("c3", DONE, png(10, 11))
    ask(b, history)
    assert ("text", live_brain.NO_EFFECT + live_brain.WORKED.format(points="[140, 300]")) in sent()


def test_after_a_driver_reset_the_apps_are_listed_and_looked_at_before_anything_else():
    # The agent says the driver session changed in the first result after it (id_ledger.RENUMBERED_SAID): the brain
    # lists the apps and looks, with no model call, and the model's next reply is planned on that look.
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Press 1", element=1)],
               [act(3, "click", app=1, title="Press C", element=9)]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2", "Stopped after 15 s: a computer_use call may not run longer. The code's worker was reset. "
                      + RENUMBERED_SAID)
    first = ask(b, history).calls[0]
    assert first["args"]["code"] == "print(computer.list_apps())" and b.calls == 2
    history += result(first["id"], "[app=1 'gnome-calculator' (running) · 1 windows]")
    look = ask(b, history).calls[0]
    assert look["args"]["code"] == "app = computer.app(1)\napp.read(view=\"both\", full=True)" and b.calls == 2
    history += result(look["id"], "Tree: full\nWindow 0", pic)
    assert ask(b, history).calls[0]["id"] == "c3"
    assert any(s[0] == "text" and s[1].startswith(live_brain.RENUMBERED) for s in sent())


def test_after_a_pause_mid_sum_the_rest_of_the_keys_wait_and_the_new_look_is_a_whole_tree():
    # Real Mac, v5 voice test 2026-12-21: 1234 typed, then "等一下" / "继续". The pause reset the driver's worker, which
    # numbers elements anew; its later reads deliver only what changed. The keys queued from the old look ran anyway,
    # and the brain's look after the reset came back as a diff, so the model kept clicking by the old numbers: each
    # key two buttons off ("12345-19÷3+65-…", 21 steps).
    pic, other = png(100, 100), png(100, 101)
    reset = ("Note: the computer_use worker was reset before this call (after a pause, a stop or the end of a task): "
             "Python variables, functions and imports from earlier calls are gone; define again what the code uses."
             "\n\n" + DONE + " " + RENUMBERED_SAID)
    keys = [{"do": "click", "title": k, "element": e} for k, e in (("×", 19), ("5", 9), ("6", 10), ("7", 4), ("8", 5))]
    b = brain([[act(1, "look", app=1)], [steps(2, 1, *keys)], [act(3, "click", app=1, title="8", element=3)]])
    history = [SYSTEM, {"role": "user", "content": "1234 × 5678"}]
    ask(b, history)
    history += result("c1", "Window 0", pic)
    first = ask(b, history).calls[0]
    assert first["id"] == "c2~1~g"  # ×, 5, 6, 7 in one call; 8 queued
    history += result(first["id"], reset, other)
    listed = ask(b, history).calls[0]
    assert listed["id"] != "c2~5", "a key aimed by the old numbers ran after the reset"
    assert listed["args"]["code"] == "print(computer.list_apps())"
    history += result(listed["id"], "[app=1 'Calculator' (running) · 1 window 'Calculator']")
    look = ask(b, history).calls[0]
    assert look["args"]["code"] == "app = computer.app(1)\napp.read(view=\"both\", full=True)"
    history += result(look["id"], "Tree: full\nWindow 0", other)
    assert ask(b, history).calls[0]["id"] == "c3"
    assert any(s[0] == "output" and s[1] == "c2" and live_brain.RESET_DROPPED in s[2] for s in every_sent())


def test_a_look_after_open_reads_the_whole_tree_not_what_changed():
    # v6 voice test 2026-12-21: open read Calculator in full; the model's own look ten seconds later, in the same
    # driver session, came back "Tree: unchanged" with no element numbers, and the model clicked at points instead.
    pic = png(100, 100)
    b = brain([[act(1, "open", app_name="Calculator", title="Open Calculator")], [act(2, "apps")],
               [act(3, "look", app=1)]])
    history = [SYSTEM, {"role": "user", "content": "12 × 34"}]
    ask(b, history)
    history += result("c1", "Window 0: 7 button 1 ... Tree: full", pic)
    ask(b, history)
    history += result("c2", "[app=1 'Calculator' (running) · 1 window 'Calculator']")
    look = ask(b, history).calls[0]
    assert look["args"]["code"] == "app = computer.app(1)\napp.read(view=\"both\", full=True)"


def every_sent():
    return [s for wire in FakeWire.opened for s in wire.sent]


def test_a_call_the_agent_refuses_for_old_numbers_drops_the_rest_of_its_reply_and_the_next_input_is_a_whole_look():
    # v5 voice test 2026-12-21: a pause reset the driver's worker, which numbers elements anew; calls planned before
    # it (one held at the gate, the rest of its group, one the model was writing) clicked by the old numbers. The
    # agent refuses such a call (id_ledger.STALE_IDS); the brain drops the rest and looks with no model call.
    pic, other = png(100, 100), png(100, 101)
    keys = [{"do": "click", "title": k, "element": e} for k, e in (("×", 19), ("5", 9), ("6", 10), ("7", 4), ("8", 5))]
    b = brain([[act(1, "look", app=1)], [steps(2, 1, *keys)], [act(3, "click", app=1, title="×", element=7)]])
    history = [SYSTEM, {"role": "user", "content": "1234 × 5678"}]
    ask(b, history)
    history += result("c1", "Tree: full\nWindow 0", pic)
    first = ask(b, history).calls[0]
    assert first["id"] == "c2~1~g"
    history += result(first["id"], STALE_IDS)
    calls = b.calls
    listed = ask(b, history).calls[0]
    assert listed["id"] != "c2~5", "a key planned with the old numbers ran after the reset"
    assert listed["args"]["code"].startswith("print(computer.list_apps())") and b.calls == calls
    history += result(listed["id"], "[app=1 'Calculator' (running) · 1 window 'Calculator']")
    look = ask(b, history).calls[0]
    assert look["args"]["code"].startswith("app = computer.app(1)\napp.read(view=\"both\", full=True)")
    history += result(look["id"], "Tree: full\nWindow 0: 7 button 3", other)
    assert ask(b, history).calls[0]["id"] == "c3"
    steps_answer = next(s[2] for s in every_sent() if s[0] == "output" and s[1] == "c2")
    assert STALE_IDS in steps_answer and live_brain.RESET_DROPPED in steps_answer  # the model is told what did not run


def test_the_same_actions_giving_the_same_picture_twice_are_said_and_not_run_a_third_time_before_a_look():
    pic, other = png(100, 100), png(100, 101)
    press = lambda i: steps(i, 1, {"do": "click", "title": "1", "element": 1}, {"do": "click", "title": "+", "element": 2})
    b = brain([[act(1, "look", app=1)], [press(2)], [act(3, "click", app=1, title="C", element=9)], [press(4)],
               [press(5)], [act(6, "look", app=1)], [press(7)]])
    history = [SYSTEM, {"role": "user", "content": "Sum"}]
    ask(b, history)
    history += result("c1", "w", pic)
    for call_id, after in (("c2~1~g", other), ("c3", pic), ("c4~1~g", other)):
        assert ask(b, history).calls[0]["id"] == call_id
        history += result(call_id, DONE, after)
    assert ask(b, history).calls[0]["id"] == "c6"  # c5 refused: the same actions, the same picture, twice
    assert ("text", live_brain.SAME_AGAIN) in sent()
    assert ("output", "c5", live_brain.BANNED) in sent()
    history += result("c6", "w", pic)
    assert ask(b, history).calls[0]["id"] == "c7~1~g"


def test_with_the_check_set_a_first_finish_is_sent_back_once_to_compare_with_the_request():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="A", element=1)],
               [act(3, "finish", answer="done")], [act(4, "finish", answer="done, A shown")]],
              VAYUN_BRAIN_CHECK="1")
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", "w", pic)
    ask(b, history)
    history += result("c2", DONE, pic)
    assert ask(b, history).text == "done, A shown"
    assert ("output", "c3", live_brain.CHECK) in sent()


def test_a_click_on_an_element_labelled_to_send_is_not_batched_whatever_its_title():
    pic = png(100, 100)
    tree = "Window 0\nTree: full\n0 window Mail\n\t7 button Enviar\n\t8 button Bold"
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Click 8", element=8), act(3, "click", app=1, title="Click 7", element=7)],
               [act(4, "apps")]])
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    history += result("c1", tree, pic)
    call = ask(b, history).calls[0]
    assert call["id"] == "c2" and "element(7)" not in call["args"]["code"]
    history += result("c2", DONE, pic)
    ask(b, history)
    assert ("output", "c3", live_brain.ASK_LATER) in sent()


def test_the_same_actions_asked_for_again_without_a_look_get_a_look_made_for_the_model_not_a_stop():
    pic, other = png(100, 100), png(100, 101)
    press = lambda i: act(i, "click", app=1, title="Tick", at=[50, 50])
    b = brain([[act(1, "look", app=1)], [press(2)], [act(3, "look", app=1)], [press(4)], [press(5)], [press(6)],
               [press(7)]])
    history = [SYSTEM, {"role": "user", "content": "Tick"}]
    ask(b, history)
    history += result("c1", "w", pic)
    for call_id in ("c2", "c3", "c4"):
        assert ask(b, history).calls[0]["id"] == call_id
        history += result(call_id, DONE if call_id != "c3" else "w", pic)
    look = ask(b, history).calls[0]  # c5 refused (told), c6 the same again: a look instead of a stop
    assert look["args"]["code"] == "app = computer.app(1)\napp.read(view=\"both\", full=True)"
    assert ("output", "c5", live_brain.BANNED) in sent() and ("output", "c6", live_brain.LOOKED_FOR_YOU) in sent()
    history += result(look["id"], "w", pic)
    assert ask(b, history).calls[0]["id"] == "c7"


def test_a_double_click_is_one_double_click_by_element_or_at_a_point_and_in_steps():
    size = (1000, 1000)
    by_element = live_brain.translate("click", {"app": 1, "title": "Open", "element": 4, "double": True}, size)
    assert "app.element(4).click(ClickOption(count=2))" in by_element["code"]
    at = live_brain.translate("click", {"app": 1, "title": "Select word", "at": [500, 500], "double": True}, size)
    assert "app.click(ClickOption(count=2), at=app.point((500, 500), window=0))" in at["code"]
    single = live_brain.translate("click", {"app": 1, "title": "Tick", "element": 4}, size)
    assert "app.element(4).click()\n" in single["code"]
    assert live_brain._POINTER.match("app.click(ClickOption(count=2), at=app.point((1, 1), window=0))")
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "click", "title": "Select 12", "at": [10, 10], "double": True},
                      {"do": "type", "title": "Type 6", "text": "6"})]])
    history = [SYSTEM, {"role": "user", "content": "Edit"}]
    ask(b, history)
    history += result("c1", "w", pic)
    assert "click(ClickOption(count=2), at=" in ask(b, history).calls[0]["args"]["code"]


def test_a_second_timeout_in_a_row_is_not_tried_a_third_time():
    pic = png(10, 10)
    b = brain([[act(1, "look", app=1)], TimeoutError(), TimeoutError(), [act(2, "apps")]])
    real = FakeWire.reply

    async def reply(self, timeout):
        if self.replies and isinstance(self.replies[0], Exception):
            raise self.replies.pop(0)
        return await real(self, timeout)

    FakeWire.reply = reply
    try:
        history = [SYSTEM, {"role": "user", "content": "Task"}]
        ask(b, history)
        with pytest.raises(TimeoutError):
            ask(b, history + result("c1", "w", pic))
    finally:
        FakeWire.reply = real
    assert len(FakeWire.opened) == 2


def test_the_same_element_clicked_again_starts_the_next_call():
    # The driver refuses a call that clicks one element twice: "9", "9" on a calculator.
    pic = png(1000, 1000)
    keys = [{"do": "click", "title": t, "element": e} for t, e in (("9", 9), ("9", 9), ("+", 3), ("9", 9))]
    b = brain([[act(1, "look", app=1)], [steps(2, 1, *keys)], [act(3, "finish", answer="ok")]])
    history = [SYSTEM, {"role": "user", "content": "Type 99+9"}]
    ask(b, history)
    history += result("c1", "w", pic)
    codes = []
    for _ in range(3):
        call = ask(b, history).calls[0]
        codes.append(call["args"]["code"])
        history += result(call["id"], DONE, pic)
    assert [c.count("app.element(9).click()") for c in codes] == [1, 1, 1]
    # Each call before the next click on that element reads the window, so its label is checked fresh.
    assert all(c.endswith('app.read(view="tree", window=0)') for c in codes[:-1])
    assert all(not clicks_repeatedly(c) for c in codes)
    assert "app.element(3).click()" in codes[1] and b.calls == 2
    assert ask(b, history).text == "ok"


def test_a_model_whose_actions_are_refused_again_and_again_ends_the_task_as_failed():
    pic = png(100, 100)
    no_target = [act(i, "click", app=1, title="Click it") for i in range(2, 7)]
    b = brain([[act(1, "look", app=1)]] + [[c] for c in no_target])
    history = [SYSTEM, {"role": "user", "content": "Click it"}]
    ask(b, history)
    with pytest.raises(live_brain.GaveUp, match="could not be carried out"):
        ask(b, history + result("c1", "w", pic))


def test_open_matches_the_app_name_not_any_text_in_a_window_title():
    listing = ("[app=0 'portal' (running) · 0 windows,\n app=1 'chrome' (running) · 1 window 'Release notes - Google "
               "Chrome',\n app=2 'win32calc' (running) · 1 window 'Untitled - Notepad']")
    b = brain([[act(1, "apps")], [act(2, "open", app_name="Notes", title="Open Notes")]])
    history = [SYSTEM, {"role": "user", "content": "Open Notes"}]
    ask(b, history)
    reply = ask(b, history + result("c1", listing))
    assert reply.calls[0]["args"]["code"] == 'app = computer.app("Notes")\napp.read(view="both")'
    assert live_brain._names_app("notepad", "win32calc", ["Untitled - Notepad"])
    assert live_brain._names_app("Calculator", "gnome-calculator", ["Calculator"])
    assert not live_brain._names_app("Notes", "chrome", ["Release notes - Google Chrome"])


def test_different_refusals_one_after_another_do_not_end_the_task():
    # Four different single refusals used to end a valid run as failed: only the same refusal three times does.
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Click it")],  # no target
               [act(3, "zoom", app=1, title="Zoom")],  # no such tool
               [act(4, "click", app=1, title="Click it")],
               [act(5, "zoom", app=1, title="Zoom")],
               [act(6, "click", app=1, title="Click it", element=2)]])
    history = [SYSTEM, {"role": "user", "content": "Click it"}]
    ask(b, history)
    assert ask(b, history + result("c1", "w", pic)).calls[0]["id"] == "c6"


def test_a_hint_about_another_window_does_not_change_the_window_points_name():
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=2)], [act(2, "click", app=2, title="Press 9", at=[100, 100])]])
    history = [SYSTEM, {"role": "user", "content": "Do it"}]
    ask(b, history)
    history += result("c1", "Window 2 was observed earlier and is absent now.\nWindow 1: \"Calculator\", App: \"x\"",
                      pic)
    assert "window=1)" in ask(b, history).calls[0]["args"]["code"]


def test_the_brains_own_titles_follow_a_chinese_request():
    pic = png(100, 100)
    b = brain([[act(1, "look", app=1)], [act(2, "wait", app=1, seconds=1)]])
    history = [SYSTEM, {"role": "user", "content": "打开计算器算一二三四乘五六七八"}]
    assert ask(b, history).calls[0]["args"]["title"] == "查看窗口"
    assert ask(b, history + result("c1", "w", pic)).calls[0]["args"]["title"] == "等待应用"
    english = brain([[act(1, "apps")]])
    assert ask(english, [SYSTEM, {"role": "user", "content": "Open the calculator"}]).calls[0]["args"]["title"] \
        == "List the running apps"


@pytest.mark.parametrize("tail", [act(4, "apps"), act(4, "look", app=2)])
def test_a_second_click_on_one_element_reads_first_in_a_group_that_is_not_fused(tail):
    # A group with apps or another app's look in it is not fused into one call: its calls still read between them,
    # so the gate checks the second click on element 9 against a fresh label (Fable's re-check of 836f4de).
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=1)],
               [act(2, "click", app=1, title="Press 9", element=9), act(3, "click", app=1, title="Press 9", element=9),
                tail]])
    history = [SYSTEM, {"role": "user", "content": "Type 99"}]
    ask(b, history)
    history += result("c1", "w", pic)
    codes = []
    for call_id in ("c2", "c3"):
        call = ask(b, history).calls[0]
        assert call["id"] == call_id
        codes.append(call["args"]["code"])
        history += result(call_id, DONE, pic)
    assert all(c.count("app.element(9).click()") == 1 for c in codes)
    assert codes[0].endswith('app.read(view="tree", window=0)')
    assert not clicks_repeatedly(codes[0] + "\n" + codes[1].split("\n", 1)[1])


def test_two_clicks_at_one_point_or_one_key_twice_go_in_calls_of_their_own():
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=1)],
               [steps(2, 1, {"do": "click", "title": "Tap", "at": [500, 500]}, {"do": "click", "title": "Tap", "at": [500, 500]},
                      {"do": "type", "title": "Type a", "text": "a"})],
               [act(3, "finish", answer="ok")]])
    history = [SYSTEM, {"role": "user", "content": "Tap twice"}]
    ask(b, history)
    history += result("c1", "w", pic)
    codes = []
    for _ in range(2):
        call = ask(b, history).calls[0]
        codes.append(call["args"]["code"])
        history += result(call["id"], DONE, pic)
    assert [c.count("app.click(at=") for c in codes] == [1, 1]
    assert not any(clicks_repeatedly(c) for c in codes)
    assert live_brain._target('app.press_key("space")') == 'app.press_key("space")'
    assert live_brain._target('app.press_key("Down")') is None  # code_loop lets other keys repeat in one call


@pytest.mark.parametrize("twice", [{"do": "click", "title": "Tap", "at": [500, 500]},
                                   {"do": "key", "title": "Space", "key": "space"},
                                   {"do": "key", "title": "Space", "key": "Space"}])
def test_a_repeat_as_the_groups_last_action_is_cut_too(twice):
    # The last action carries the group's read after it: the repeat was missed and the fused call refused.
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=1)], [steps(2, 1, twice, dict(twice))], [act(3, "finish", answer="ok")]])
    history = [SYSTEM, {"role": "user", "content": "Twice"}]
    ask(b, history)
    history += result("c1", "w", pic)
    codes = []
    for _ in range(2):
        call = ask(b, history).calls[0]
        codes.append(call["args"]["code"])
        history += result(call["id"], DONE, pic)
    assert not any(clicks_repeatedly(c) for c in codes)
    assert all(c.endswith('app.read(view="tree", window=0)') for c in codes[:-1])


def test_typed_text_that_looks_like_a_read_is_not_taken_for_one():
    pic = png(1000, 1000)
    b = brain([[act(1, "look", app=1)],
               [act(2, "type", app=1, title="Type", text="q app.read( z"),
                act(3, "click", app=1, title="Press 9", element=9), act(4, "look", app=2)]])
    history = [SYSTEM, {"role": "user", "content": "Type"}]
    ask(b, history)
    history += result("c1", "w", pic)
    call = ask(b, history).calls[0]
    assert call["args"]["code"].endswith('app.read(view="tree", window=0)')


# ---- point clicks: on the grid, and in the run's log --------------------------------------------------------------

@pytest.mark.parametrize("at", [[1200, 500], [500, -1], [1000.5, 0], [500, 1001]])
def test_a_point_off_the_grid_is_not_run_rather_than_moved_to_its_edge(at):
    # The v6 calculator test: points in another convention (raw pixels for y), clamped to the edge, pressed keys.
    with pytest.raises(live_brain.Refused) as why:
        live_brain.translate("click", {"app": 1, "at": at}, (294, 446))
    assert str(why.value) == live_brain.OFF_GRID.format(at=json.dumps(at))
    with pytest.raises(live_brain.Refused):
        live_brain.translate("drag", {"app": 1, "from": [10, 10], "to": at}, (294, 446))
    with pytest.raises(live_brain.Refused):
        live_brain.translate("scroll", {"app": 1, "at": at}, (294, 446))


def test_the_grids_edges_are_on_it():
    code = live_brain.translate("click", {"app": 1, "at": [0, 1000]}, (294, 446))["code"]
    assert "app.point((0, 445), window=0)" in code
    code = live_brain.translate("click", {"app": 1, "at": [1000, 0]}, (294, 446))["code"]
    assert "app.point((293, 0), window=0)" in code


def test_an_off_grid_point_goes_back_to_the_model_unrun():
    pic = png(294, 446)
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Press 8", at=[300, 2000])],
               [act(3, "click", app=1, title="Press 8", element=12)]])
    history = [SYSTEM, {"role": "user", "content": "8"}]
    ask(b, history)
    history += result("c1", "Window 0", pic)
    assert ask(b, history).calls[0]["id"] == "c3"
    assert ("output", "c2", live_brain.OFF_GRID.format(at="[300, 2000]")) in sent()


def test_a_point_actions_numbers_go_to_the_run_log():
    pic = png(294, 446)
    marks = []
    b = brain([[act(1, "look", app=1)], [act(2, "click", app=1, title="Press 7", at=[500, 500])],
               [act(3, "drag", app=1, title="Draw", **{"from": [0, 0], "to": [1200, 10]})],
               [act(4, "finish", answer="no")]])
    b.mark = lambda event, **fields: marks.append((event, fields))
    history = [SYSTEM, {"role": "user", "content": "7"}]
    ask(b, history)
    history += result("c1", "Window 0", earlier(pic))
    ask(b, history)
    history += result("c2", DONE, pic)
    assert ask(b, history).text == "no"
    assert marks == [
        ("brain_point", {"point": "click", "app": 1, "size": [294, 446], "at": [500, 500], "px": [[146, 222]]}),
        ("brain_point", {"point": "drag", "app": 1, "size": [294, 446], "from": [0, 0], "to": [1200, 10],
                         "not_run": True})]


PAUSED = ("Stopped: the user paused the task while this call ran. The code's worker was reset: its Python variables "
          "are gone, and some of its input may have been sent; read the window before acting again.")


def test_an_open_reads_the_app_it_starts_so_its_first_click_needs_no_other_look():
    # Fable's re-check of 923503b: the open's whole tree did not count as a look, so every open cost a refusal, a
    # false "driver was reset" note, the apps and a look.
    pic, session = png(100, 100), [0]
    b = brain([[act(1, "open", app_name="Notes")], [act(2, "click", app=2, title="New", element=3)],
               [act(3, "finish", answer="ok")]])
    history = [SYSTEM, {"role": "user", "content": "Open Notes"}]
    ask(b, history)
    history += result("c1", 'Window 0: "Notes", App: "Notes"\nTree: full\nWindow 0: 3 button New', pic)
    assert ask(b, history).calls[0]["id"] == "c2"
    assert not any(s[0] == "output" and s[2].startswith("Not run") for s in sent())


def test_when_looks_keep_failing_the_brain_stops_relooking_and_the_model_hears_the_refusal():
    # Fable: with no cap, every input got a relook, the apps and a look, forever. After REACT_MOST relooks in a row
    # with no action of the model's through, the agent's refusal goes to the model, which decides (keys, say).
    pic = png(100, 100)
    b = brain([[act(i, "click", app=2, title=f"New {i}", element=i + 2)] for i in (1, 2, 3, 4)]
              + [[act(5, "key", app=2, title="New", key="cmd+n")]])
    history = [SYSTEM, {"role": "user", "content": "New note"}]
    ran, looks = [], 0
    for _ in range(14):
        reply = ask(b, history)
        if not reply.calls:
            break
        call = reply.calls[0]
        looks += call["id"].startswith("osk_look")
        ran.append(call["id"])
        code = call["args"]["code"]
        history += result(call["id"], "ComputerUseError: app has no window | Effect: none"
                          if "read(view=\"both\", full=True)" in code
                          else "[app=2 'Notes' (running) · 1 window 'Notes']" if "list_apps" in code
                          else STALE_IDS if ".element(" in code else DONE, pic)
        if call["id"] == "c5":
            break
    assert looks == live_brain.REACT_MOST
    assert ("output", "c3", STALE_IDS) in every_sent() and "c5" in ran




# ---- which brain, and the wire it is given ------------------------------------------------------------------------
GEMINI = {"VAYUN_BRAIN": "gemini-live"}


def test_an_unpriced_region_is_refused_when_the_brain_is_made_and_one_wire_serves_each_connection():
    with pytest.raises(ValueError, match="^Set DASHSCOPE_REGION to a priced region$"):
        live_brain.wires({**ENV, "DASHSCOPE_REGION": "mars"}, None)
    with pytest.raises(ValueError, match="workspace ID"):
        live_brain.wires({**ENV, "DASHSCOPE_WORKSPACE_ID": ""}, None)
    wire = live_brain.wires(ENV, None)()
    assert (wire.model, wire.reopen_at, wire.pictures_at) == (live_qwen.MODEL, 24000, 6)


def test_the_qwen_wire_prices_a_reply_by_its_region():
    usage = {"input_tokens": 1000, "output_tokens": 10, "input_tokens_details": {"audio_tokens": 0},
             "output_tokens_details": {"audio_tokens": 0}}

    class Socket:
        async def send(self, text):
            assert json.loads(text) == {"type": "response.create"}

        async def recv(self):
            return json.dumps({"type": "response.done", "response": {"usage": usage}})

    wire = live_brain.QwenWire({**ENV, "DASHSCOPE_REGION": "ap-southeast-1"})
    wire.ws = Socket()
    reply = asyncio.run(wire.reply(5))
    assert reply.usd == live_qwen.price(usage, "ap-southeast-1") != live_qwen.price(usage, "cn-beijing")
    assert reply.input_tokens == 1000


def test_the_gemini_brain_uses_the_session_it_is_given_and_says_what_to_do_without_one():
    session = object()
    assert live_brain.wires(GEMINI, lambda: session)() is session
    with pytest.raises(AgentFailed, match="Streaming needs a Gemini API key. Add it in Settings"):
        live_brain.wires(GEMINI, None)


def test_the_wires_own_limits_decide_when_a_new_connection_starts():
    class Small(FakeWire):
        reopen_at = 500  # below the 1000 tokens each FakeWire reply reports

    replies = [[act(1, "apps")], live_brain.Reply(text="note"), [act(2, "apps")]]
    FakeWire.opened = []
    b = live_brain.LiveBrain(GEMINI, wire=lambda: Small(replies), start=False)
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    ask(b, history)
    ask(b, history + result("c1", "[app=1 'A' (running) · 1 window 'A']"))
    assert len(FakeWire.opened) == 2 and b.model == "a-live-model"


def test_a_wire_that_costs_nothing_never_reaches_the_cap():
    replies = [live_brain.Reply(calls=[act(i, "apps")]) for i in range(1, 4)]
    b = brain(replies)
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    for i in range(1, 4):
        assert ask(b, history).calls[0]["id"] == f"c{i}"
        history += result(f"c{i}", "[app=1 'A' (running) · 1 window 'A']")
    assert b.spent == 0.0


def gemini(replies, start=False):
    FakeWire.opened = []
    return live_brain.LiveBrain(GEMINI, wire=lambda: FakeWire(replies), start=start)


# ---- a scope that shares only some apps ---------------------------------------------------------------------------
SCOPE = OneApp("Calculator")


def in_scope(replies, request="Add 5 and 6", steps=20):
    """The brain as the agent runs it in a scope: calls that the scope refuses return its words."""
    b = gemini(replies, start=True)
    history = [SYSTEM, {"role": "user", "content": SCOPE.instructions(preamble_act() + request)}]
    codes = []
    for _ in range(steps):
        reply = ask(b, history)
        if not reply.calls:
            return b, history, codes, reply
        call = reply.calls[0]
        code = call["args"]["code"]
        refusal = SCOPE.refusal(code)
        codes.append((code, refusal))
        history += result(call["id"], refusal or DONE + "\nWindow 0\nTree: full\n3 button 5",
                          None if refusal else png(100 + len(codes), 100))
    raise AssertionError("the task did not end")


def test_in_a_scope_the_model_opens_the_app_by_name_and_every_call_after_the_refused_list_runs():
    b, _, codes, reply = in_scope([
        [act(1, "open", app_name="Calculator", title="Open Calculator")],
        [act(2, "click", app=1, title="Press 5", element=3), act(3, "click", app=1, title="Press +", element=4)],
        [act(4, "click", app=1, title="Press 6", at=[500, 500]), act(5, "click", app=1, title="Press =", at=[10, 10])],
        [act(6, "type", app="Calculator", title="Type", text="import time\ntime.sleep(1)\nx", element=3, enter=True)],
        [act(7, "key", app=1, title="Clear", key="Escape")],
        [act(8, "drag", app=1, title="Drag", **{"from": [0, 0], "to": [10, 10]})],
        [act(9, "scroll", app=1, title="Down", direction="down")],
        [act(10, "click", app=1, title="Select", element=3, double=True), act(11, "wait", app=1, seconds=0.5)],
        [act(12, "look", app=1)], [act(13, "finish", answer="11")], [act(14, "finish", answer="11")]])
    assert reply.text == "11"
    assert codes[0] == ("print(computer.list_apps())", SCOPE.refusal("print(computer.list_apps())"))
    assert codes[1][0] == 'app = computer.app("Calculator")\napp.read(view="both", full=True)'
    assert codes[2][0] == ('app = computer.app("Calculator")\napp.element(3).click()\napp.element(4).click()\n'
                           'app.read(view="both", window=0)')
    assert [refusal for _, refusal in codes[1:]] == [None] * (len(codes) - 1)
    # Two points of a picture are two calls: no sleep may stand between them.
    assert [c.count("app.point(") for c, _ in codes[3:5]] == [1, 1]
    assert json.dumps("import time\ntime.sleep(1)\nx") in codes[5][0]


def test_the_model_is_told_the_scopes_rule_and_to_name_an_app_and_gets_its_number():
    b, _, _, _ = in_scope([[act(1, "open", app_name="Calculator", title="Open Calculator")],
                           [act(2, "finish", answer="ok")]])
    first, told = sent()[0][1], sent()[1][1]
    assert first == SCOPE.instructions("Add 5 and 6")  # the scope's words stay, those for a code-writing model go
    assert told.startswith(live_brain.GIVEN["apps"]) and told.endswith(live_brain.NO_LIST)
    assert next(s[2] for s in sent() if s[:2] == ("output", "c1")).startswith("This is app 1 (Calculator).\n")


def test_in_a_scope_apps_and_a_number_never_given_are_answered_without_a_call():
    b = gemini([[act(1, "apps")], [act(2, "look", app=4)], [act(3, "look", app=0)]], start=True)
    history = [SYSTEM, {"role": "user", "content": SCOPE.instructions("Go")}]
    first = ask(b, history).calls[0]
    history += result(first["id"], SCOPE.refusal(first["args"]["code"]))
    with pytest.raises(live_brain.GaveUp):  # the same refusal three times
        ask(b, history)
    assert [s for s in sent() if s[0] == "output"] == [("output", f"c{i}", live_brain.NO_LIST) for i in (1, 2)]


def test_after_a_reset_in_a_scope_the_app_is_looked_at_without_asking_for_the_list_again():
    b = gemini([[act(1, "open", app_name="Calculator", title="Open Calculator")],
               [act(2, "click", app=1, title="Press 5", element=3)], [act(3, "finish", answer="ok")]], start=True)
    history = [SYSTEM, {"role": "user", "content": SCOPE.instructions("Go")}]
    first = ask(b, history).calls[0]
    history += result(first["id"], SCOPE.refusal(first["args"]["code"]))
    ask(b, history)
    history += result("c1", "Window 0\nTree: full\n3 button 5", png(10, 10))
    ask(b, history)
    history += result("c2", STALE_IDS)
    look = ask(b, history).calls[0]
    assert look["args"]["code"] == 'app = computer.app("Calculator")\napp.read(view="both", full=True)'
    history += result(look["id"], "Window 0\nTree: full\n5 button 5", png(10, 11))
    assert ask(b, history).text == "ok"
    assert any(s[0] == "text" and s[1].startswith(live_brain.RENUMBERED) for s in sent())


def test_a_new_connection_in_a_scope_is_told_the_numbers_given_so_far():
    b, history, _, _ = in_scope([[act(1, "open", app_name="Calculator", title="Open Calculator")],
                                 [act(2, "finish", answer="ok")], [act(3, "look", app=1)]])
    asyncio.run(b.close())
    code = ask(b, history + [{"role": "assistant", "content": "ok"}, {"role": "user", "content": "Again"}]).calls[0]
    assert 'computer.app("Calculator")' in code["args"]["code"]
    assert sent(1)[0][1].endswith(live_brain.NO_LIST + "\nThis is app 1 (Calculator).")


@pytest.mark.parametrize("why", [STEERED_NOTE, INTERRUPTED])
def test_a_list_that_a_new_instruction_or_a_pause_cut_is_no_scope(why):
    b = gemini([[act(1, "look", app=2)]], start=True)
    history = [SYSTEM, {"role": "user", "content": "Go"}]
    first = ask(b, history).calls[0]
    assert "computer.app(2)" in ask(b, history + result(first["id"], why)).calls[0]["args"]["code"]


def test_in_a_scope_the_brain_waits_itself_before_the_code_reads(monkeypatch):
    slept = []

    async def sleep(seconds):
        slept.append(seconds)

    monkeypatch.setattr(live_brain.asyncio, "sleep", sleep)
    _, _, codes, _ = in_scope([[act(1, "open", app_name="Calculator", title="Open Calculator")],
                               [act(2, "wait", app=1, seconds=3)],
                               [act(3, "click", app=1, title="Press 5", element=3), act(4, "wait", app=1, seconds=2)],
                               [act(5, "finish", answer="ok")]])
    assert slept == [3.0, 2.0]
    assert codes[2][0] == codes[4][0] == 'app = computer.app("Calculator")\napp.read(view="both", window=0)'


@pytest.mark.parametrize("answer", ["129312 plus 1231 results in 130,543.",
                                    "It equals one hundred thirty thousand, five hundred forty-three."])
def test_a_number_the_window_does_not_show_is_sent_back_once(answer):
    b = gemini([[act(1, "click", app=1, element=3, title="Equals")], [act(2, "finish", answer=answer)],
                [act(3, "finish", answer="It shows 194,442.")]])
    history = [SYSTEM, {"role": "user", "content": "Add 129312 and 1231"}]
    ask(b, history)
    reply = ask(b, history + result("c1", "Window 0\nTree: full\n1 text \"194\u202f442\"\n2 text \"129\u202f312 + 1\u202f231\""))
    assert ("output", "c2", live_brain.UNSEEN.format(numbers="130543", shown="194442, 129312, 1231")) in sent() and reply.text == "It shows 194,442."


@pytest.mark.parametrize("answer", ["The sum is 130,543.", "The sum is one hundred thirty thousand five hundred forty three",
                                    "Done: 2 of 12 rows", "Done"])
def test_an_answer_with_what_the_window_shows_ends_the_task_at_once(answer):
    b = gemini([[act(1, "click", app=1, element=3, title="Equals")], [act(2, "finish", answer=answer)]])
    history = [SYSTEM, {"role": "user", "content": "Add 129312 and 1231"}]
    ask(b, history)
    assert ask(b, history + result("c1", "Window 0\nTree: full\n1 text \"130\u202f543\"")).text == answer


def test_a_result_that_is_never_shown_is_sent_back_three_times_at_most():
    """Live, 2026-12-22: sent back once, the model claimed the right sum over a wrong display in 4 of 4."""
    claim = "The sum is 130543"
    b = gemini([[act(1, "click", app=1, element=3, title="Equals")], *[[act(n, "finish", answer=claim)] for n in range(2, 6)]])
    history = [SYSTEM, {"role": "user", "content": "Add 129312 and 1231"}]
    ask(b, history)
    assert ask(b, history + result("c1", "Window 0\nTree: full\n1 image")).text == claim
    back = live_brain.UNSEEN.format(numbers="130543", shown="no such number")
    assert [s[1] for s in sent() if s[0] == "output" and s[2] == back] == ["c2", "c3", "c4"]


KEYPAD = "Window 0\nTree: full\n10 button 7 | 11 button 8\n17 button 1 | 18 button 2\n20 button Add\nElements [button]: 30 Clear | 31 OK | 32 OK"


def clicked(title, **where):
    b = gemini([[act(1, "look", app=1)], [act(2, "click", app=1, title=title, **where)]])
    history = [SYSTEM, {"role": "user", "content": "Add"}]
    ask(b, history)
    return ask(b, history + result("c1", KEYPAD, png(1000, 1000))).calls[0]["args"]["code"]


@pytest.mark.parametrize("title, element", [("Type 1", 17), ("Click button 2", 18), ("press add", 20), ("Click Clear", 30),
                                            ("键入7", 10)])
def test_a_point_goes_to_the_listed_control_that_the_title_names(title, element):
    """Live, 2026-12-22: pointed at in the picture, 1 was 7 and every sum came out wrong."""
    code = clicked(title, at=[100, 500])
    assert f"element({element})" in code and "point(" not in code


@pytest.mark.parametrize("title", ["Click OK", "Pick the red dot", "Type 9", "Click"])  # two of them, not listed, no name
def test_a_point_at_anything_else_is_clicked(title):
    b = gemini([[act(1, "look", app=1)], [act(2, "click", app=1, title=title, at=[100, 500])]])
    history = [SYSTEM, {"role": "user", "content": "Add"}]
    ask(b, history)
    reply = ask(b, history + result("c1", KEYPAD, png(1000, 1000)))
    assert "app.point((100, 500)" in reply.calls[0]["args"]["code"]


def test_the_check_before_the_end_is_asked_for_once_and_not_after_another_reason():
    asked = {live_brain.CHECK_VARIABLE: "1"}
    history = [SYSTEM, {"role": "user", "content": "Add 2 and 3"}]
    b = brain([[act(1, "apps")], [act(2, "finish", answer="5")], [act(3, "finish", answer="5")]], **asked)
    ask(b, history)
    assert ask(b, history + result("c1", "apps")).text == "5" and ("output", "c2", live_brain.CHECK) in sent()
    b = brain([[act(1, "apps")], [act(2, "finish", answer="It is wrong")], [act(3, "finish", answer="5")]], **asked)
    ask(b, history)
    assert ask(b, history + result("c1", "apps")).text == "5" and ("output", "c2", live_brain.OFF) in sent()


def test_a_real_calculator_s_keys_are_found_by_name():
    tree = live_brain.slim(CALCULATOR)
    assert [live_brain._as_titled({"title": f"Type {key}", "at": [1, 1]}, tree)["element"] for key in "1790"] == [17, 9, 11, 22]
    clear = {"title": "全部清除", "element": 6}
    assert live_brain._as_titled(clear, tree) == clear  # its last sign alone, 除, is the key that divides
    assert live_brain._as_titled({"title": "点击 乘", "element": 6}, tree)["element"] == 12


def test_a_number_with_the_driver_s_marks_and_spaces_in_it_is_one_number():
    assert live_brain._long_numbers("4 text \u200e129\u200e\u202f\u200e312\u200e+\u200e1\u202f231") == ["129312", "1231"]


@pytest.mark.parametrize("title, element, hit", [("Type 7", 7, 10), ("Type 1", 18, 17), ("Type 1", 17, 17),
                                                 ("Clear", 10, 10), ("Press Clear", 11, 11)])
def test_a_key_is_clicked_by_the_name_in_the_title(title, element, hit):
    """Live, 2026-12-22: "Type 9" clicked element 9, which is the key 7: the plan was right in 1 of 24 by number, in 16
    by title. A longer name may stand on a screen twice, so its element is kept."""
    assert f"element({hit})" in clicked(title, element=element)


def test_an_answer_may_repeat_the_request_s_numbers_that_the_display_shows_no_more():
    answer = "129312 plus 1231 is 130543"
    b = gemini([[act(1, "click", app=1, element=3, title="Equals")], [act(2, "finish", answer=answer)]])
    history = [SYSTEM, {"role": "user", "content": "ADD 1231 AND ONE HUNDRED TWENTY NINE THOUSAND THREE HUNDRED TWELVE"}]
    ask(b, history)
    assert ask(b, history + result("c1", "Window 0\nTree: full\n4 text \u200e130\u202f543")).text == answer


FRONT, OTHER = ((Path(__file__).parent / "fixtures" / "driver-two-windows" / name).read_text(encoding="utf-8")
                for name in ("front.txt", "other.txt"))  # one app's two windows, read on a Mac on 2026-12-22


def two_windows(*replies):
    """The brain after its look at an app with two windows, of which the driver shows window 0, and the history so far."""
    b = gemini([[act(1, "look", app=1)], *replies])
    history = [SYSTEM, {"role": "user", "content": "Find a train"}]
    ask(b, history)
    return b, history + result("c1", FRONT, png(1000, 1000))


def test_a_point_goes_into_the_window_that_the_picture_shows():
    """Live, 2026-12-22: the driver names the other window first, and clicks on one picture went into the other window."""
    b, history = two_windows([act(2, "click", app=1, title="Click the page", at=[500, 500])])
    code = ask(b, history).calls[0]["args"]["code"]
    assert "window=0" in code and "window=1" not in code


def test_the_model_is_told_of_the_other_window_and_stays_in_the_one_it_chooses():
    b, history = two_windows([act(2, "look", app=1, window=1)],
                             [act(3, "click", app=1, title="Click the page", at=[500, 500])], [act(4, "look", app=1)],
                             [act(5, "look", app=1, window=0)])
    chosen = ask(b, history).calls[0]["args"]["code"]
    told = live_brain.OTHER_WINDOWS.format(shown=0, others='1 "Mock Travel"')
    assert any(told in s[-1] for s in sent())
    assert 'app.read(view="both", window=1, full=True)' in chosen
    history += result("c2", OTHER, png(1000, 1000))
    assert "window=1" in ask(b, history).calls[0]["args"]["code"]
    history += result("c3", "Action [dispatched]\n" + OTHER, png(1000, 1000))
    assert 'app.read(view="both", window=1, full=True)' in ask(b, history).calls[0]["args"]["code"]
    history += result("c4", OTHER, png(1000, 1000))
    assert 'app.read(view="both", window=0, full=True)' in ask(b, history).calls[0]["args"]["code"]


def test_a_chosen_window_that_is_gone_is_chosen_no_more():
    b, history = two_windows([act(2, "look", app=1, window=1)], [act(3, "look", app=1)])
    ask(b, history)
    history += result("c2", "ComputerUseError: window 1 is not in this app")
    assert 'app.read(view="both", full=True)' in ask(b, history).calls[0]["args"]["code"]


def test_an_app_with_one_window_gets_no_word_about_others():
    b = gemini([[act(1, "look", app=1)], [act(2, "look", app=1)]])
    history = [SYSTEM, {"role": "user", "content": "Read"}]
    ask(b, history)
    ask(b, history + result("c1", CALCULATOR, png(1000, 1000)))
    assert not any("Other windows" in s[-1] for s in sent())
