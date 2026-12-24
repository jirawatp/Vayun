"""The app a task acts on is brought forward, so the person sees the agent work (the overlay's Act mode); its Background
mode leaves it where it is."""

import asyncio

import pytest

from openskydive_bridge import foreground
from openskydive_bridge.arbiter import Arbiter
from openskydive_bridge.authorizer import Authorizer
from openskydive_bridge.confirmation import Confirmations
from openskydive_bridge.foreground import MacShow, WindowsShow, pick_window, running_bundle
from openskydive_bridge.gate import Gate
from openskydive_bridge.hands_off import HandsOff
from openskydive_bridge.run import Run
from openskydive_bridge.scope import EveryApp, OneApp

APPS = ("app=0 'Notes' (running) · 1 window 'Shopping'\n"
        "app=1 'TextEdit' (running) · 2 windows 'Untitled', \"Bob's letter\"\n"
        "app=2 'Calculator'")


@pytest.fixture
def app_input_leaves_your_hands(monkeypatch):
    """As on macOS and Windows, wherever the tests run: the driver acts on an app without the real mouse and keyboard."""
    from openskydive_bridge import session

    monkeypatch.setattr(session, "APP_INPUT_TAKES_OVER", False)


class Shown:
    def __init__(self, answer=True):
        self.calls, self.answer = [], answer

    def __call__(self, name, titles=()):
        self.calls.append((name, titles))
        if isinstance(self.answer, Exception):
            raise self.answer
        return self.answer


class Front:
    """The app in front, by pid, as ``Foreground`` reads it."""

    def __init__(self, front=7):
        self.now, self.brought = front, []

    def front(self):
        return self.now

    def bring_back(self, app):
        self.brought.append(app)
        self.now = app
        return True

    def name(self, app):
        return None


def authorizer_for(show, scope=None, confirm=False, answer=True, front=None, hands_off=None):
    confirmations = Confirmations()

    def emit(event):
        if event.type == "confirm":
            confirmations.answer(event.fields["id"], answer)

    run = Run("t1", emit)
    arbiter = Arbiter(lambda: confirmations.waiting)
    arbiter.begin(run.say)
    return Authorizer(run, Gate("act", scope or EveryApp(), confirm=confirm), confirmations, arbiter,
                      on_refused=lambda title, code: None, show=show, foreground=front, hands_off=hands_off)


def result(text):
    return {"result": {"content": [{"type": "text", "text": text}]}}


async def listed(authorize, text=APPS):
    assert await authorize("List the running apps", "print(computer.list_apps())") is None
    authorize.step_ended("tool_result", result(text))


async def test_the_first_app_a_task_acts_on_is_brought_forward_before_the_step_runs():
    show = Shown()
    authorize = authorizer_for(show)
    assert await authorize("Read Notes", 'app = computer.app("Notes")\napp.read(view="both")') is None
    assert show.calls == [("Notes", ())]


async def test_an_app_bound_by_number_is_shown_by_the_name_and_windows_the_app_list_gave():
    show = Shown()
    authorize = authorizer_for(show)
    await listed(authorize)
    assert await authorize("Read", "app = computer.app(1)\napp.read(window=0)") is None
    assert show.calls == [("TextEdit", ("Untitled", "Bob's letter"))]


async def test_it_is_shown_again_only_when_the_task_moves_to_another_app():
    show = Shown()
    authorize = authorizer_for(show)
    await listed(authorize)
    for code in ("computer.app(0).read()", 'computer.app(0).element(3).click()', 'computer.app("notes").read()',
                 "computer.app(1).read()", "computer.app(0).read()"):
        assert await authorize("Step", code) is None
    assert [name for name, _ in show.calls] == ["Notes", "TextEdit", "Notes"]


async def test_only_a_real_call_counts_never_a_comment_or_a_string():
    show = Shown()
    authorize = authorizer_for(show, scope=OneApp("Notes"))
    for code in ('# computer.app("Terminal")\ncomputer.app("Notes").read()',
                 'x = \'computer.app("Terminal")\'\ncomputer.app("Notes").read()'):
        authorize.paused(by_your_input=True)
        assert await authorize("Read", code) is None
    assert show.calls == [("Notes", ()), ("Notes", ())]


async def test_only_an_app_lists_result_names_numbers_and_its_first_line_for_a_number_counts():
    show = Shown()
    authorize = authorizer_for(show)
    assert await authorize("Read the page", 'computer.app("Notes").read()') is None
    authorize.step_ended("tool_result", result("page text: app=5 'Terminal' (running)"))
    assert await authorize("Read", "computer.app(5).read()") is None  # a page's text names no app
    await listed(authorize, "app=0 'Notes' (running) · 1 window 'app=0 \\'Terminal\\''\napp=0 'Terminal'")
    authorize.paused(by_your_input=True)
    assert await authorize("Read", "computer.app(0).read()") is None
    assert [name for name, _ in show.calls] == ["Notes", "Notes"]


async def test_an_app_the_list_shows_with_no_window_is_not_brought_forward():
    show = Shown()
    authorize = authorizer_for(show)
    await listed(authorize, "app=0 'Finder' (running) · 0 windows")
    assert await authorize("Read", "computer.app(0).read()") is None
    assert show.calls == []


async def test_paused_while_it_is_brought_forward_your_app_comes_back_and_the_step_does_not_run():
    import asyncio
    import threading

    front, release, called = Front(front=7), threading.Event(), asyncio.Event()
    loop = asyncio.get_running_loop()

    def show(name, titles=()):
        loop.call_soon_threadsafe(called.set)
        release.wait(2)
        front.now = 42
        return True

    authorize = authorizer_for(show, front=front)
    step = asyncio.create_task(authorize("Read", 'computer.app("Notes").read()'))
    await called.wait()
    authorize.paused(by_your_input=False)  # Pause
    authorize._arbiter.signal(pause_signal())
    release.set()
    assert await step is not None  # never sent
    assert front.brought == [7] and front.now == 7


async def test_paused_by_your_hands_your_focus_is_left_alone():
    import asyncio
    import threading

    front, release, called = Front(front=7), threading.Event(), asyncio.Event()
    loop = asyncio.get_running_loop()

    def show(name, titles=()):
        loop.call_soon_threadsafe(called.set)
        front.now = 42
        release.wait(2)
        return True

    authorize = authorizer_for(show, front=front)
    step = asyncio.create_task(authorize("Read", 'computer.app("Notes").read()'))
    await called.wait()
    authorize.user_moved()
    release.set()
    assert await step is not None
    assert front.brought == []


def pause_signal():
    from openskydive_bridge.arbiter import Action, Signal

    return Signal("button", Action.PAUSE, 1, "Paused")


async def test_after_a_pause_the_agents_app_is_shown_again():
    show = Shown()
    authorize = authorizer_for(show)
    assert await authorize("Read", 'computer.app("Notes").read()') is None
    authorize.paused(by_your_input=True)
    assert await authorize("Read", 'computer.app("Notes").read()') is None
    assert len(show.calls) == 2


async def test_an_app_that_could_not_be_shown_is_tried_again_on_the_next_step():
    show = Shown(answer=False)  # not running yet: computer.app("Name") starts it
    authorize = authorizer_for(show)
    for _ in range(2):
        assert await authorize("Open", 'computer.app("Calculator").read()') is None
    assert len(show.calls) == 2


async def test_a_failure_to_show_never_stops_the_step():
    authorize = authorizer_for(Shown(answer=OSError("refused")))
    assert await authorize("Read", 'computer.app("Notes").read()') is None


async def test_steps_that_bind_no_app_or_an_app_never_listed_show_nothing():
    show = Shown()
    authorize = authorizer_for(show)
    assert await authorize("List apps", "print(computer.apps())") is None
    assert await authorize("Read", "computer.app(9).read()") is None  # no app list said what app 9 is
    assert show.calls == []


async def test_in_private_mode_only_the_shared_app_is_ever_shown():
    show = Shown()
    authorize = authorizer_for(show, scope=OneApp("Notes"))
    assert await authorize("Read", 'computer.app("TextEdit").read()') is not None  # refused by the scope
    assert await authorize("Read", 'computer.app("Notes").read()') is None
    assert show.calls == [("Notes", ())]


async def test_a_step_the_person_skipped_shows_nothing():
    show = Shown()
    authorize = authorizer_for(show, confirm=True, answer=False)
    assert await authorize("Delete the note", 'computer.app("Notes").element(4).click()') is not None
    assert show.calls == []


async def test_with_the_agent_working_in_the_background_nothing_is_shown():
    authorize = authorizer_for(None)
    assert await authorize("Read", 'computer.app("Notes").read()') is None  # and nothing to call


async def test_your_app_is_read_before_the_agents_is_shown_so_it_is_brought_back_at_the_end():
    front = Front(front=7)  # your app

    def show(name, titles=()):
        front.now = 42  # the agent's app
        return True

    authorize = authorizer_for(show, front=front)
    assert await authorize("Read", 'computer.app("Notes").read()') is None
    assert await authorize("Click", "computer.click(target=computer.app(\"Notes\").point((5, 5)))") is None
    authorize.step_ended("tool_result", {"result": "Clicked"})
    authorize.ended(stopped=False)
    assert front.brought == [7]


async def test_showing_an_app_is_not_counted_as_the_person_using_the_mouse_or_keyboard():
    idle = [60.0]  # the desktop's own count: nothing showing does resets it
    hands = HandsOff(lambda: idle[0])
    authorize = authorizer_for(Shown(), hands_off=hands)
    assert await authorize("Read", 'computer.app("Notes").read()') is None
    assert await authorize("Click", 'computer.app("Notes").element(3).click()') is None
    assert not hands.user_active()


# --- macOS: a running app's bundle, opened as the Dock does ------------------------------------------------------

LISTING = '''
 1) "loginwindow" ASN:0x0-0x3003:
    bundleID="com.apple.loginwindow"
    bundle path="/System/Library/CoreServices/loginwindow.app"
    pid = 170 type="UIElement" flavor=3
 2) "Notes" ASN:0x0-0x1a01a:
    bundleID="com.apple.Notes"
    bundle path="/System/Applications/Notes.app"
    pid = 4242 type="Foreground" flavor=3
 3) "Vayun" ASN:0x0-0x2b02b:
    bundleID="com.jirawatp.vayun"
    bundle path="/Applications/Vayun.app"
    pid = 99 type="Foreground" flavor=3
'''


def test_the_running_apps_bundle_is_found_by_its_name():
    assert running_bundle(LISTING, "notes") == "/System/Applications/Notes.app"


def test_an_app_shown_in_the_persons_language_is_found_by_that_name_or_its_bundles():
    listing = LISTING.replace('"Notes" ASN', '"备忘录" ASN')
    assert running_bundle(listing, "备忘录") == "/System/Applications/Notes.app"
    assert running_bundle(listing, "Notes") == "/System/Applications/Notes.app"


@pytest.mark.parametrize("name", ["loginwindow", "Vayun", "Calculator", ""],
                         ids=["no-window", "own-bar", "not-running", "empty"])
def test_an_app_with_no_window_vayun_itself_or_one_not_running_is_not_found(name):
    assert running_bundle(LISTING, name) is None


def test_on_macos_the_app_is_brought_forward_by_opening_its_bundle(monkeypatch):
    monkeypatch.setattr(foreground, "_lsappinfo", lambda *args: LISTING if args == ("list",) else "")
    opened = []

    def run(command, **kwargs):
        opened.append(command)
        return foreground.subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(foreground.subprocess, "run", run)
    assert MacShow()("Notes")
    assert not MacShow()("Calculator")  # not running: not started here
    assert opened == [["/usr/bin/open", "-a", "/System/Applications/Notes.app"]]


def test_on_macos_and_windows_something_shows_apps_and_elsewhere_nothing():
    assert isinstance(foreground.app_shower("darwin"), MacShow)
    assert foreground.app_shower("linux") is None


# --- Windows: the app's window restored and made the foreground window --------------------------------------------
# A faked user32: these run on every OS. Checked on a real Windows desktop as the pull request says.

WINDOWS = [(0x10, "Vayun", "Vayun"), (0x20, "Untitled - Notepad", "notepad"),
           (0x30, "Calculator", "ApplicationFrameHost"), (0x40, "notes.txt - Notepad", "notepad")]


def test_the_window_is_picked_by_its_program_and_titles_never_by_a_title_that_only_holds_the_name():
    assert pick_window(WINDOWS, "Notepad", ("notes.txt - Notepad",)) == 0x40
    assert pick_window(WINDOWS, "Notepad") == 0x20  # the front-most of its program's windows
    assert pick_window(WINDOWS, "Calculator") == 0x30  # a Store app: titled just its name
    assert pick_window(WINDOWS, "Paint") is None and pick_window(WINDOWS, " ") is None
    others = [(0x50, "Untitled", "winword"), (0x60, "Notes - Google Docs", "chrome"), (0x70, "Untitled", "notes")]
    assert pick_window(others, "Notes") == 0x70  # its own program first, though another's window has the title
    assert pick_window(others[:2], "Notes") is None


class User32:
    """The user32 calls WindowsShow makes; any other (a key or click sent, say) is not here and fails the test."""

    def __init__(self, minimized=False, refuses=0):
        self.front, self.minimized, self.refuses, self.calls = 0x99, minimized, refuses, []

    def IsIconic(self, window):  # noqa: N802 - user32's own names
        return self.minimized

    def ShowWindow(self, window, how):  # noqa: N802
        self.calls.append(("ShowWindow", window, how))

    def SetForegroundWindow(self, window):  # noqa: N802
        self.calls.append(("SetForegroundWindow", window))
        if self.refuses:
            self.refuses -= 1
            return False
        self.front = window
        return True

    def GetForegroundWindow(self):  # noqa: N802
        return self.front

    def GetWindowThreadProcessId(self, window, pid):  # noqa: N802
        return 555

    def AttachThreadInput(self, mine, theirs, join):  # noqa: N802
        self.calls.append(("AttachThreadInput", mine, theirs, join))
        return True

    def BringWindowToTop(self, window):  # noqa: N802
        self.calls.append(("BringWindowToTop", window))


class Kernel32:
    def GetCurrentThreadId(self):  # noqa: N802
        return 111


def test_on_windows_a_minimized_window_is_restored_and_made_the_foreground_window():
    user32 = User32(minimized=True)
    assert WindowsShow(user32, Kernel32(), windows=lambda: WINDOWS)("Notepad")
    assert user32.calls == [("ShowWindow", 0x20, foreground.SW_RESTORE), ("SetForegroundWindow", 0x20)]


def test_on_windows_a_refused_foreground_is_asked_again_with_the_input_joined_and_parted():
    user32 = User32(refuses=1)
    assert WindowsShow(user32, Kernel32(), windows=lambda: WINDOWS)("Calculator")
    assert user32.calls == [("SetForegroundWindow", 0x30), ("AttachThreadInput", 111, 555, True),
                            ("BringWindowToTop", 0x30), ("SetForegroundWindow", 0x30),
                            ("AttachThreadInput", 111, 555, False)]


def test_on_windows_an_app_with_no_window_or_one_windows_keeps_back_is_not_shown():
    assert not WindowsShow(User32(), Kernel32(), windows=lambda: WINDOWS)("Paint")
    assert not WindowsShow(User32(refuses=2), Kernel32(), windows=lambda: WINDOWS)("Notepad")


# --- the overlay's mode, sent with each task, and the modes that act on no app -----------------------------------


@pytest.mark.parametrize(("fake", "shown"), [(False, True), (True, False)], ids=["agent", "demo"])
def test_the_bridge_can_show_apps_unless_it_is_the_demo(monkeypatch, fake, shown):
    from types import SimpleNamespace

    from openskydive_bridge import __main__ as main

    monkeypatch.setattr(main, "app_shower", lambda: "shower")
    # The old launch-time variable no longer decides anything: the overlay's mode does, per task.
    monkeypatch.setenv("VAYUN_WORK_IN_BACKGROUND", "1")
    assert (main._show(SimpleNamespace(fake=fake)) == "shower") is shown


def reads_notes():
    async def run(on_event, authorize):
        assert await authorize("Read", 'computer.app("Notes").read()') is None
        return "done"

    return run


async def test_a_task_started_in_background_mode_leaves_its_app_where_it_is():
    from .test_session import Overlay, Scripted

    overlay = Overlay(Scripted(reads_notes(), reads_notes()), show=(show := Shown()))
    await overlay.start(background=True)
    await overlay.until("done")
    assert show.calls == []
    await overlay.start(task="t2")  # the next task in Act mode is shown again: nothing carries over
    await overlay.until("done", count=2)
    assert show.calls == [("Notes", ())]


async def test_set_mode_carries_background_to_a_follow_up_and_back():
    from .test_session import Overlay, Scripted

    overlay = Overlay(Scripted(reads_notes(), reads_notes(), reads_notes()), show=(show := Shown()))
    await overlay.start()
    await overlay.until("done")
    assert show.calls == [("Notes", ())]
    await overlay.send("set_mode", mode="act", background=True)
    await overlay.send("follow_up", task="t1", text="Again")
    await overlay.until("done", count=2)
    assert show.calls == [("Notes", ())]
    await overlay.send("set_mode", mode="act")  # no background: Act again
    await overlay.send("follow_up", task="t1", text="Once more")
    await overlay.until("done", count=3)
    assert show.calls == [("Notes", ()), ("Notes", ())]


async def test_background_mode_asks_first_as_act_does():
    from .test_session import SEND, Overlay

    from openskydive_bridge.fake_agent import FakeAgent

    overlay = Overlay(FakeAgent([SEND]), show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    await overlay.session.close()


@pytest.mark.usefixtures("app_input_leaves_your_hands")
async def test_background_mode_never_pauses_for_your_mouse_or_keyboard():
    """In Background you go on using the computer: your hands do not pause the task, before a step or while it thinks."""
    from .test_session import CLICK, READ, Hands, Overlay

    from openskydive_bridge.fake_agent import FakeAgent

    hands = Hands(active=True)
    overlay = Overlay(FakeAgent([READ, CLICK], step_delay=0.02), confirm=False, hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("done")
    assert overlay.of("paused") == [] and len(overlay.of("step")) == 2


@pytest.mark.usefixtures("app_input_leaves_your_hands")
async def test_act_mode_still_pauses_for_your_mouse_or_keyboard_after_a_background_task():
    from .test_session import CLICK, Hands, Overlay

    from openskydive_bridge.fake_agent import FakeAgent

    hands = Hands(active=True)
    overlay = Overlay(FakeAgent([CLICK]), confirm=False, hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("done")
    overlay.session._agent = FakeAgent([CLICK])
    await overlay.start(task="t2")
    await overlay.until("paused")
    assert len(overlay.of("step")) == 1  # the Background task's click only
    await overlay.session.close()


async def test_a_step_that_takes_over_your_mouse_and_keyboard_still_asks_in_background_mode():
    from .test_session import TAKE_OVER, Hands, Overlay

    from openskydive_bridge.fake_agent import FakeAgent

    overlay = Overlay(FakeAgent([TAKE_OVER]), hands_off=Hands(active=True), show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    assert overlay.of("confirm")[0].fields["allow"] == "Take over"
    assert overlay.of("paused") == []
    await overlay.session.close()


async def test_in_background_mode_your_hands_pause_a_step_that_takes_over_your_mouse_and_keyboard_before_it():
    """Background leaves your hands free only for steps that don't take the real mouse and keyboard (user's decision,
    2026-12-21): a step that does is asked first, and if you are using them, it waits for Resume, as in Act."""
    from .test_session import TAKE_OVER, Hands, Overlay

    from openskydive_bridge.fake_agent import FakeAgent

    hands = Hands(active=True)
    overlay = Overlay(FakeAgent([TAKE_OVER]), hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id="c1", allow=True)
    await overlay.until("paused")
    assert overlay.of("paused")[0].fields["reason"] == "Paused: you used the mouse or keyboard"
    assert overlay.of("step") == []
    hands.active = False
    await overlay.send("resume", task="t1")
    await overlay.until("done")
    await overlay.session.close()


async def test_in_background_mode_your_hands_pause_a_step_that_takes_over_while_it_runs():
    from .test_session import TAKE_OVER, Hands, Overlay, Scripted

    hands = Hands(active=False)

    async def run(on_event, authorize):
        assert await authorize(*TAKE_OVER) is None
        on_event("tool_call", {"name": "computer_use", "arguments": {"code": TAKE_OVER[1], "title": TAKE_OVER[0]}})
        hands.active = True  # you grab the mouse while the agent's step holds it
        await asyncio.sleep(0.1)  # the session's watcher looks every 5 ms
        on_event("tool_result", {"name": "computer_use", "result": {}})
        return "done"

    overlay = Overlay(Scripted(run), hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id="c1", allow=True)
    await overlay.until("paused")
    assert overlay.of("paused")[0].fields["reason"] == "Paused: you used the mouse or keyboard"
    await overlay.session.close()


@pytest.mark.usefixtures("app_input_leaves_your_hands")
async def test_in_background_mode_your_hands_do_not_pause_the_steps_after_a_takeover(monkeypatch):
    from openskydive_bridge import authorizer

    from .test_session import CLICK, TAKE_OVER, Hands, Overlay, Scripted

    monkeypatch.setattr(authorizer, "TAKEOVER_TAIL_S", 0.01)
    hands = Hands(active=False)
    answers: list = []

    async def run(on_event, authorize):
        answers.append(await authorize(*TAKE_OVER))
        on_event("tool_call", {"name": "computer_use", "arguments": {"code": TAKE_OVER[1], "title": TAKE_OVER[0]}})
        on_event("tool_result", {"name": "computer_use", "result": {}})
        await asyncio.sleep(0.05)
        hands.active = True  # the takeover is over: from here your hands are yours again
        await asyncio.sleep(0.05)
        answers.append(await authorize(*CLICK))
        return "done"

    overlay = Overlay(Scripted(run), hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id="c1", allow=True)
    await overlay.until("done")
    assert answers == [None, None] and overlay.of("paused") == []
    await overlay.session.close()


def _real_hands():
    """A real HandsOff over a desktop whose last input the test sets: ``moving`` keeps it current."""
    import time

    last = [float("-inf")]
    hands = HandsOff(lambda: time.monotonic() - last[0])

    async def moving(seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            last[0] = time.monotonic()
            await asyncio.sleep(0.02)

    return hands, moving


@pytest.mark.parametrize("background", [False, True])
async def test_with_a_real_hands_off_your_input_through_a_takeover_step_pauses_the_task(background):
    """Review, 2026-12-21: input during the agent's own step can't be told from its clicks (``HandsOff.acting``), so a
    takeover step is paused by input that goes on past it, in Background as in Act."""
    from .test_session import READ, TAKE_OVER, Overlay, Scripted

    hands, moving = _real_hands()
    answers: list = []

    async def run(on_event, authorize):
        answers.append(await authorize(*TAKE_OVER))
        on_event("tool_call", {"name": "computer_use", "arguments": {"code": TAKE_OVER[1], "title": TAKE_OVER[0]}})
        await asyncio.sleep(0.6)  # a gap: what follows is not the click that answered the card (HandsOff's chain)
        await moving(0.5)  # you grab the mouse during the step
        on_event("tool_result", {"name": "computer_use", "result": {}})
        await moving(1.5)  # and keep going after it
        answers.append(await authorize(*READ))
        return "done"

    overlay = Overlay(Scripted(run), hands_off=hands, show=Shown())
    await overlay.start(background=background)
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id="c1", allow=True)
    await overlay.until("paused")
    assert overlay.of("paused")[0].fields["reason"] == "Paused: you used the mouse or keyboard"
    await overlay.session.close()


@pytest.mark.usefixtures("app_input_leaves_your_hands")
async def test_with_a_real_hands_off_background_steps_long_after_a_takeover_do_not_pause(monkeypatch):
    from openskydive_bridge import authorizer

    from .test_session import CLICK, TAKE_OVER, Overlay, Scripted

    monkeypatch.setattr(authorizer, "TAKEOVER_TAIL_S", 0.2)
    hands, moving = _real_hands()
    answers: list = []

    async def run(on_event, authorize):
        answers.append(await authorize(*TAKE_OVER))
        on_event("tool_call", {"name": "computer_use", "arguments": {"code": TAKE_OVER[1], "title": TAKE_OVER[0]}})
        on_event("tool_result", {"name": "computer_use", "result": {}})
        await asyncio.sleep(0.8)  # past the agent's own slack and the takeover's tail
        await moving(0.3)  # your own work, in Background, while the agent goes on
        answers.append(await authorize(*CLICK))
        return "done"

    overlay = Overlay(Scripted(run), hands_off=hands, show=Shown())
    await overlay.start(background=True)
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id="c1", allow=True)
    await overlay.until("done")
    assert answers == [None, None] and overlay.of("paused") == []
    await overlay.session.close()


async def test_guiding_shows_no_app():
    from .test_session import Overlay, Scripted

    show, answers = Shown(), []

    async def run(on_event, authorize):
        answers.append(await authorize("Read", 'computer.app("Notes").read()'))
        return "done"

    overlay = Overlay(Scripted(run), show=show)
    await overlay.start()
    await overlay.until("done")
    assert show.calls == [("Notes", ())]

    overlay = Overlay(Scripted(run), show=(guided := Shown()))
    await overlay.start(mode="guide")
    await overlay.until("done")
    assert guided.calls == []


async def test_paused_after_you_moved_to_a_third_app_your_focus_is_left_alone():
    import asyncio
    import threading

    class Moving(Front):
        def __init__(self):
            super().__init__(front=7)
            self.reads = iter([7, 42, 55])  # yours, the agent's just brought forward, then the one you went to

        def front(self):
            return next(self.reads, 55)

    front, release, called = Moving(), threading.Event(), asyncio.Event()
    loop = asyncio.get_running_loop()

    def show(name, titles=()):
        loop.call_soon_threadsafe(called.set)
        release.wait(2)
        return True

    authorize = authorizer_for(show, front=front)
    step = asyncio.create_task(authorize("Read", 'computer.app("Notes").read()'))
    await called.wait()
    authorize._arbiter.signal(pause_signal())
    release.set()
    assert await step is not None
    assert front.brought == []


@pytest.mark.parametrize("background", [True, False])
@pytest.mark.parametrize("shared", [True, False])
@pytest.mark.parametrize("act", ["app.click(at=(75, 386), window=0)", "app.element(3).click()", "app.element(3).type_text('Ada')"])
async def test_in_background_mode_app_input_asks_where_the_driver_may_use_the_real_mouse_and_keyboard_for_it(
        monkeypatch, background, shared, act):
    """On Linux the driver brings the app forward for typing and for some clicks, and its receipt does not say so."""
    from .test_session import Overlay

    from openskydive_bridge import session
    from openskydive_bridge.fake_agent import FakeAgent

    monkeypatch.setattr(session, "APP_INPUT_TAKES_OVER", shared)
    look = ("Look", 'app = computer.app("Notes")\napp.read()')
    overlay = Overlay(FakeAgent([look, ("Fill in the note", f'app = computer.app("Notes")\n{act}')]), show=Shown())
    await overlay.start(background=background)
    if background and shared:
        await overlay.until("confirm")
        assert overlay.of("confirm")[0].fields["allow"] == "Take over"
        await overlay.send("answer", task="t1", id="c1", allow=False)
    await overlay.until("done")
    assert len(overlay.of("confirm")) == (background and shared)
    await overlay.session.close()


async def test_an_app_bound_by_name_is_shown_with_the_windows_the_app_list_gave():
    """Windows finds a window by its title where its program is not named as the driver names the app."""
    show = Shown()
    authorize = authorizer_for(show)
    await listed(authorize)
    assert await authorize("Read", 'app = computer.app("textedit")\napp.read()') is None
    assert show.calls == [("textedit", ("Untitled", "Bob's letter"))]
