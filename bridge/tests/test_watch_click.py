"""watch_and_click: asked about first, holds to one control, every click through the bridge, stops within a cycle.

The windows are synthetic (``control_scenes``), delivered as the driver delivers them: rulers and a
2x capture's text lines.
"""

import asyncio
import dataclasses
from types import SimpleNamespace

import pytest

from openskydive_bridge import driver_options, watch_click
from openskydive_bridge.gate import Gate, takes_over_input
from openskydive_bridge.locate_model import Located
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.watch_click import MAX_CLICKS, MAX_SECONDS, TARGET_LIMIT, TextFrames, WatchAndClick

from .control_scenes import Button, Text, page, window

NEXT = page(Button("Next", 150, 200))
POINT = NEXT.centres["Next"]


class Desk:
    """The window's looks in turn (the last repeats), the toolkit's click, and the bridge's answers, in one log."""

    def __init__(self, scenes=(NEXT,), answer=None, later=None, clock=None):
        import time

        self.scenes = list(scenes)
        self.clock = clock or time.monotonic
        self.answer = answer  # to the question
        self.later = later  # to each later click: None lets it run
        self.log: list = []
        self.windows: list = []
        self.asked: list = []
        self.on_click = None
        self.last = self.scenes[0]

    async def read(self, app, window=None):
        self.windows.append(window)
        self.log.append("look")
        self.last = self.scenes.pop(0) if len(self.scenes) > 1 else self.scenes[0]
        return dataclasses.replace(self.last.frame, taken_at=self.clock()), self.last.found

    async def step(self, name, arguments):
        self.log.append(("click", arguments["code"]))
        if self.on_click:
            self.on_click()
        return SimpleNamespace(isError=False, content=[])

    async def authorize(self, title, code, **keywords):
        self.asked.append((title, code, keywords))
        if keywords.get("probe"):
            self.log.append("probe")
            return None
        if keywords.get("always_ask"):
            self.log.append("ask")
            return self.answer
        self.log.append("let")
        return self.later


class Model:
    """Points at the named control in the picture last read, or at given points in turn."""

    name = "stand-in"

    def __init__(self, desk, target="Next", points=None, score=0.9):
        self.desk, self.target, self.points, self.score = desk, target, list(points or []), score

    def locate(self, image, description):
        if self.points:
            x, y = self.points.pop(0) if len(self.points) > 1 else self.points[0]
        else:
            x, y = self.desk.last.centres[self.target]
        return Located(x, y, self.score)


class Hands:
    """HandsOff's interface: the user's input shows up after ``after`` clicks of the loop."""

    def __init__(self, after=None):
        self.after, self.clicks, self.calls = after, 0, []

    def started(self, grace=None):
        self.calls.append(("started", grace))

    def acting(self):
        self.calls.append("acting")

    def acted(self):
        self.clicks += 1
        self.calls.append("acted")

    def user_active(self):
        return self.after is not None and self.clicks >= self.after

    def readable(self):
        return True


async def inline(function, *args):
    return function(*args)


async def nap(seconds):
    return


def loop(desk, model=None, **kwargs):
    kwargs.setdefault("watch", Hands())
    kwargs.setdefault("front", lambda: 5)
    kwargs.setdefault("holds", lambda: 0)
    kwargs.setdefault("sleep", nap)
    kwargs.setdefault("system", "darwin")  # on Linux it also needs a screen stream (the tests at the end)
    if "clock" in kwargs:
        desk.clock = kwargs["clock"]
    return WatchAndClick(desk.read, model or Model(desk), desk.step, desk.authorize, run=inline, **kwargs)


def DarwinClicker(*args, **kwargs):  # noqa: N802 - WatchAndClick, as macOS unless a test names a system
    kwargs.setdefault("system", "darwin")  # on Linux it also needs a screen stream (the tests at the end)
    return WatchAndClick(*args, **kwargs)


def clicks(desk):
    return [entry for entry in desk.log if isinstance(entry, tuple)]


# The stand-in has no quick options. At module import pytest has not yet replaced the installed driver.
TARGET = f'computer.app("Wizard").point(({POINT[0]:g}, {POINT[1]:g}), window=0)'
CLICK = f"computer.click(target={TARGET})"


async def test_it_checks_scope_looks_asks_then_takes_the_control_and_clicks_each_time_through_the_bridge():
    desk = Desk()
    done = await loop(desk)({"app": "Wizard", "target": "the Next button", "max_clicks": 3})
    assert desk.log == ["probe", "look", "ask", "look", "let", ("click", CLICK)] + ["look", "let", ("click", CLICK)] * 2
    probe, question, *later = desk.asked
    assert probe[2] == {"probe": True}
    title, code, keywords = question
    assert code == CLICK and takes_over_input(code) and keywords["always_ask"] is True
    token = keywords["repeat"]
    assert [k for _, _, k in later] == [{"repeat": token}] * 3  # every click, with the agreement, not asked again
    assert '"the Next button"' in title and f"at {POINT}" in title.replace(", ", ", ")
    assert 'the text "next"' in title and "best candidate" in title and "gives one even when" in title
    assert "up to 3 times" in title and "only this control" in title
    assert done.clicks == 3 and done.ended == "limit_clicks"
    assert "the Next button" not in str(done.record)


async def test_private_mode_or_a_dry_run_refuses_before_anything_is_read():
    desk = Desk()

    async def refuse(title, code, **keywords):
        desk.asked.append(keywords)
        return "Not run: Private mode shares only one app"

    tool = DarwinClicker(desk.read, Model(desk), desk.step, refuse, run=inline, watch=Hands(), holds=lambda: 0)
    done = await tool({"app": "Wizard", "target": "Next"})
    assert done.ended == "refused" and desk.log == [] and desk.asked == [{"probe": True}]


async def test_a_no_means_nothing_more_is_looked_at_or_clicked():
    desk = Desk(answer="Not run: the user chose Skip.")
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.ended == "refused" and desk.log == ["probe", "look", "ask"] and clicks(desk) == []


async def test_a_control_that_changed_while_the_user_was_asked_is_never_clicked():
    desk = Desk([NEXT, page(Button("Install", 150, 200))])
    done = await loop(desk, Model(desk, points=[POINT]))({"app": "Wizard", "target": "Next"})
    assert done.ended == "changed_while_asked" and clicks(desk) == []
    assert '"install"' in done.text and '"next"' in done.text


async def test_a_button_whose_words_change_after_a_click_stops_it_there():
    follow, unfollow = page(Button("Follow", 150, 200)), page(Button("Unfollow", 150, 200))
    desk = Desk([follow, follow, unfollow])
    done = await loop(desk, Model(desk, points=[follow.centres["Follow"]]))({"app": "Feed", "target": "Follow"})
    assert done.clicks == 1 and done.ended == "changed" and "unfollow" in done.text


async def test_the_next_page_of_a_wizard_stops_it():
    later = page(Button("Next", 150, 200), body=("Choose where to install it.", "Pick a folder with space."))
    desk = Desk([NEXT, NEXT, later])
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.clicks == 1 and done.ended == "changed" and "most of the window" in done.text


async def test_a_counter_beside_its_button_keeps_counting():
    def counter(value):
        return window([Text("Likes", 120, 214), Text(str(value), 160, 214), Button("+", 200, 200, w=40)])

    desk = Desk([counter(0), counter(0), counter(1), counter(2), counter(3)])
    done = await loop(desk, Model(desk, "+"))({"app": "Likes", "target": "the + button", "max_clicks": 4})
    assert done.clicks == 4 and done.ended == "limit_clicks"


async def test_a_moving_target_is_not_followed():
    from .control_scenes import Icon

    first = window([Icon("cell", 100, 100, (255, 204, 0), 40), Text("Score 0", 60, 30)])
    moved = window([Icon("cell", 220, 160, (255, 204, 0), 40), Text("Score 1", 60, 30)])
    desk = Desk([first, first, moved])
    done = await loop(desk, Model(desk, "cell"))({"app": "Game", "target": "the lit cell"})
    assert done.clicks == 1 and done.ended == "changed" and "off the control" in done.text


async def test_without_text_recognition_it_asks_nothing_and_clicks_nothing():
    desk = Desk([page(Button("Next", 150, 200), recognised=False)])
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.ended == "no_text" and "ask" not in desk.log and clicks(desk) == []


async def test_when_the_bridge_holds_a_later_click_it_ends_there():
    desk = Desk(later="Not run: the repeated clicking the user agreed to has ended")
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.clicks == 0 and done.ended == "held" and clicks(desk) == [] and "has ended" in done.text


async def test_your_input_stops_it_before_the_next_click():
    desk = Desk()
    done = await loop(desk, watch=Hands(after=2))({"app": "Wizard", "target": "Next"})
    assert done.clicks == 2 and done.ended == "user_input"


async def test_a_pause_stops_it_within_a_cycle_and_no_click_follows_it():
    desk, holds = Desk(), [0]
    desk.on_click = lambda: holds.__setitem__(0, 1) if len(clicks(desk)) == 2 else None
    done = await loop(desk, holds=lambda: holds[0])({"app": "Wizard", "target": "Next"})
    assert done.clicks == 2 and done.ended == "paused"


async def test_a_stop_ends_it_within_a_cycle_and_touches_no_app():
    desk = Desk()
    started = asyncio.Event()
    desk.on_click = started.set
    task = asyncio.create_task(loop(desk, sleep=asyncio.sleep)({"app": "Wizard", "target": "Next", "max_clicks": 1000}))
    await started.wait()
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert not hasattr(watch_click, "desktop_foreground")  # it never brings an app forward itself


async def test_limits_are_capped_whatever_is_asked():
    desk = Desk()
    done = await loop(desk)({"app": "Wizard", "target": "Next", "max_clicks": 10 ** 9, "max_seconds": 10 ** 9})
    assert done.record["max_clicks"] == MAX_CLICKS and done.record["max_seconds"] == MAX_SECONDS


async def test_the_time_limit_ends_it():
    now = [0.0]

    def clock():
        now[0] += 0.05
        return now[0]

    desk = Desk()
    done = await loop(desk, clock=clock)({"app": "Wizard", "target": "Next", "max_seconds": 3})
    assert done.ended == "limit_seconds" and 0 < done.clicks < 10


@pytest.mark.parametrize("arguments", [
    {"app": "", "target": "x"}, {"app": "A"}, {"app": "A", "target": "x", "max_clicks": 0},
    {"app": "A", "target": "x", "max_seconds": -1}, {"app": "A", "target": "x" * (TARGET_LIMIT + 1)}, "not json",
])
async def test_bad_arguments_ask_nothing_and_click_nothing(arguments):
    desk = Desk()
    done = await loop(desk)(arguments)
    assert done.ended == "invalid" and desk.log == []


async def test_a_point_outside_the_window_or_a_guess_is_never_asked_about():
    for model in (lambda d: Model(d, points=[(399 + 20, 100)]), lambda d: Model(d, score=0.05)):
        desk = Desk()
        done = await loop(desk, model(desk))({"app": "Wizard", "target": "Next"})
        assert done.ended in ("outside", "not_found") and "ask" not in desk.log and clicks(desk) == []


async def test_a_model_that_cannot_run_ends_it_with_no_local_folder_in_what_the_model_is_told():
    from openskydive_bridge.locate_model import BackendError

    class Broken(Model):
        def locate(self, image, description):
            raise BackendError("model.safetensors in /Users/someone/.cache/vayun is not the pinned revision")

    desk = Desk()
    done = await loop(desk, Broken(desk))({"app": "Wizard", "target": "Next"})
    assert done.ended == "model" and clicks(desk) == [] and "cannot run here" in done.text, done.text
    assert "/Users" not in done.text and "/Users" not in str(done.record)


async def test_a_picture_older_than_a_second_is_read_again_not_clicked():
    now = [0.0]

    class Slow(Model):
        def locate(self, image, description):
            now[0] += 1.5  # the model answered 1.5 s after the picture
            return super().locate(image, description)

    desk = Desk(clock=lambda: now[0])
    done = await loop(desk, Slow(desk), clock=lambda: now[0])({"app": "Wizard", "target": "Next"})
    assert done.ended == "too_slow" and clicks(desk) == []


async def test_clicks_are_at_least_a_fifth_of_a_second_apart():
    waits = []

    async def sleep(seconds):
        waits.append(seconds)

    desk = Desk()
    await loop(desk, sleep=sleep, clock=lambda: 10.0)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert waits and all(abs(wait - 0.2) < 1e-9 for wait in waits)


async def test_a_click_that_never_finishes_ends_it(monkeypatch):
    monkeypatch.setattr(watch_click, "CALL_TIMEOUT", 0.01)
    desk = Desk()

    async def hang(name, arguments):
        await asyncio.sleep(10)

    tool = DarwinClicker(desk.read, Model(desk), hang, desk.authorize, run=inline, watch=Hands(), holds=lambda: 0,
                         sleep=nap)
    done = await tool({"app": "Wizard", "target": "Next"})
    assert done.ended == "driver_timeout"


async def test_without_a_way_to_see_your_input_it_does_not_run():
    desk = Desk()
    for watch in (None, SimpleNamespace(readable=lambda: False)):
        done = await loop(desk, watch=watch)({"app": "Wizard", "target": "Next"})
        assert done.ended == "unsafe" and desk.log == []


def test_the_loops_own_input_watch_says_whether_the_desktop_can_be_read():
    from openskydive_bridge.watch_click import input_watch

    assert input_watch(lambda: 5.0).readable() and not input_watch(lambda: None).readable()
    assert not input_watch(None).readable()


async def test_your_input_between_clicks_a_cycle_apart_stops_it_with_its_own_watch():
    from openskydive_bridge.watch_click import input_watch

    now, idle = [100.0], [0.0]
    watch = input_watch(lambda: idle[0])
    watch._clock = lambda: now[0]  # noqa: SLF001 - a test clock
    watch.started()
    now[0] += 3  # past the grace after the yes
    watch.acting()
    now[0] += 0.05
    watch.acted()
    now[0] += 0.3
    idle[0] = 0.1  # you moved 0.2 s after its click, before the next one 0.6 s apart
    assert watch.user_active()


# --- one read gives the picture and its text lines ---------------------------------------------------------------

def driver_reply(scene, code):
    """What the driver answers to the check code: the read's caption and picture, and the printed lines."""
    import base64
    import contextlib
    import io
    import struct

    width, height = scene.found["source"]
    header = b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR" + struct.pack(">II", width, height)
    elements = tuple(SimpleNamespace(label=label, rect=tuple(rect)) for label, *rect in scene.found["elements"])
    observation = SimpleNamespace(source_screenshot=header, visual=SimpleNamespace(elements=elements, detail=""))
    computer = SimpleNamespace(app=lambda selector: SimpleNamespace(read=lambda **options: observation))
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        exec(code, {"computer": computer})  # noqa: S102 - the bridge's own code, as the driver runs it
    caption = (f"Image 1.1\nImage: window {scene.frame.width}x{scene.frame.height} px\n"
               'Window 0: "Wizard", App: Wizard\n'
               "Window state (independent samples during capture): onScreen=true; ownerForeground=true.\n")
    return SimpleNamespace(isError=False, content=[
        SimpleNamespace(type="text", text=caption + out.getvalue()),
        SimpleNamespace(type="image", data=base64.b64encode(scene.frame.data).decode())])


async def test_one_read_gives_the_picture_and_its_text_lines_and_is_asked_about():
    asked, sent = [], []

    async def authorize(title, code):
        asked.append(title)

    async def call(name, arguments):
        sent.append(arguments["title"])
        return driver_reply(NEXT, arguments["code"])

    frame, found = await TextFrames(call, authorize)("Wizard")
    assert (frame.width, frame.height, frame.margins) == (NEXT.frame.width, NEXT.frame.height, (64, 38))
    assert [line[0] for line in found["elements"]] == [line[0] for line in NEXT.found["elements"]]
    assert asked == sent == ["Look at the app"]


async def test_a_reply_without_the_picture_or_the_lines_gives_no_look():
    async def allow(title, code):
        return None

    async def lines_only(name, arguments):
        reply = driver_reply(NEXT, arguments["code"])
        return SimpleNamespace(isError=False, content=reply.content[:1])

    async def picture_only(name, arguments):
        reply = driver_reply(NEXT, "pass")
        return reply

    assert isinstance(await TextFrames(lines_only, allow)("Wizard"), str)
    assert "no text recognition lines" in await TextFrames(picture_only, allow)("Wizard")


# --- with the bridge's own Authorizer (review round 3, N2) -------------------------------------------------------

def authorizer_for(confirm=False, *, confirm_all=False):
    from openskydive_bridge.arbiter import Arbiter
    from openskydive_bridge.authorizer import Authorizer
    from openskydive_bridge.confirmation import Confirmations
    from openskydive_bridge.run import Run

    confirmations, questions = Confirmations(), []

    def emit(event):
        if event.type == "confirm":
            questions.append(event.fields["question"])
            confirmations.answer(event.fields["id"], True)

    run = Run("t1", emit)
    arbiter = Arbiter(lambda: confirmations.waiting)
    arbiter.begin(run.say)
    authorizer = Authorizer(run, Gate("act", EveryApp(), confirm=confirm, confirm_all=confirm_all), confirmations, arbiter,
                            on_refused=lambda title, code: None)
    return authorizer, arbiter, questions


GLOBAL = {"result": {"receipts": [{"transport": "globalHID", "state": "invoked"}]}}


@pytest.mark.parametrize("confirm", [False, True])
async def test_with_the_bridges_authorizer_it_asks_once_and_no_click_is_taken_for_input_nobody_asked_about(confirm):
    authorizer, _, questions = authorizer_for(confirm)
    desk = Desk()

    async def step(name, arguments):  # as the session does with the toolkit's report of the click
        await desk.step(name, arguments)
        authorizer.step_ended("tool_result", GLOBAL)
        return SimpleNamespace(isError=False, content=[])

    tool = DarwinClicker(desk.read, Model(desk), step, authorizer, run=inline, watch=Hands(), holds=lambda: 0,
                         sleep=nap, front=lambda: 5)
    done = await tool({"app": "Wizard", "target": "Next", "max_clicks": 4})
    assert done.clicks == 4 and len(questions) == 1
    assert not authorizer._missed  # noqa: SLF001 - the bug the review found: every later step taken as taking over
    # The task's next step through the app's own input is not taken as taking over the mouse.
    assert await authorizer("Type", 'computer.app("Wizard").element(3).type_text("x")') is None
    assert len(questions) == 1 or confirm


async def test_a_control_at_the_windows_own_buttons_is_never_asked_about():
    corner = page(Button("Zoom", 2, 2), body=())
    desk = Desk(scenes=(corner,))
    done = await loop(desk, Model(desk, target="Zoom"), system="darwin")({"app": "Wizard", "target": "Zoom"})
    assert done.ended == "buttons" and not clicks(desk)
    assert not [a for a in desk.asked if a[2].get("always_ask")]
    elsewhere = await loop(Desk(), system="darwin")({"app": "Wizard", "target": "Next", "max_clicks": 1})
    assert elsewhere.ended == "limit_clicks"


async def test_another_app_in_front_after_the_first_click_stops_the_control_mode_too():
    desk, app = Desk(), [5]

    def clicked():
        if len(clicks(desk)) == 2:
            app[0] = 9  # another app comes forward after the second click

    desk.on_click = clicked
    done = await loop(desk, front=lambda: app[0])({"app": "Wizard", "target": "Next"})
    assert done.ended == "front_changed" and done.clicks == 2 and done.record["front_checked"]
    for front in (lambda: None, None):  # it cannot be read now, or not at all here
        desk = Desk()
        unread = await loop(desk, front=front)({"app": "Wizard", "target": "Next", "max_clicks": 3})
        assert unread.ended == "front_unknown" and unread.clicks == 1 and len(clicks(desk)) == 1
        assert not unread.record["front_checked"] and "could not be read" in unread.text
    once = await loop(Desk(), front=lambda: None)({"app": "Wizard", "target": "Next", "max_clicks": 1})
    assert once.ended == "limit_clicks" and once.clicks == 1  # a single click is still allowed


# --- the audit of 4b6e648: one window, the app in front, the agreement's end -------------------------------------

def test_the_check_code_reads_the_window_it_is_given():
    from openskydive_bridge.point_check import check_code

    mark = "OSD_POINT_CHECK_" + "0" * 32
    assert check_code("Wizard", mark, 3).startswith(
        'osd_check = computer.app("Wizard").read(view="image", visual="always", window=3)\n')
    assert check_code(7, mark).startswith('osd_check = computer.app(7).read(view="image", visual="always")\n')
    assert ", window=" not in check_code("Wizard", mark)


async def test_every_later_look_reads_the_window_asked_about_and_every_click_names_it():
    desk = Desk()
    done = await loop(desk)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.clicks == 3 and desk.windows[0] is None and set(desk.windows[1:]) == {0}
    assert all(code.endswith(", window=0))") for _, code in clicks(desk))
    question = next(k for _, _, k in desk.asked if k.get("always_ask"))
    assert question["repeat"].window == 0


@pytest.mark.parametrize("later", [page(Button("Next", 150, 200), title="Settings"),
                                   page(Button("Next", 150, 200), size=(420, 300))], ids=["title", "size"])
async def test_a_window_with_another_title_or_size_stops_it(later):
    desk = Desk([NEXT, NEXT, later])
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.ended == "window_changed" and done.clicks == 1


async def test_a_picture_that_does_not_say_its_window_is_never_asked_about():
    desk = Desk([page(Button("Next", 150, 200))])
    desk.scenes = [dataclasses.replace(desk.scenes[0], frame=dataclasses.replace(desk.scenes[0].frame, caption=""))]
    done = await loop(desk)({"app": "Wizard", "target": "Next"})
    assert done.ended == "no_picture" and "which window" in done.text and "ask" not in desk.log


async def test_with_the_real_authorizer_the_agreement_is_revoked_when_the_loop_ends():
    from openskydive_bridge.authorizer import REPEAT_ENDED

    authorizer, _, questions = authorizer_for()
    desk, tokens = Desk([NEXT, NEXT, NEXT, page(Button("Install", 150, 200))]), []

    async def authorize(title, code, **keywords):
        if keywords.get("repeat") is not None and keywords["repeat"] not in tokens:
            tokens.append(keywords["repeat"])
        return await authorizer(title, code, **keywords)

    async def step(name, arguments):
        await desk.step(name, arguments)
        authorizer.step_ended("tool_result", GLOBAL)
        return SimpleNamespace(isError=False, content=[])

    revoked = []

    def revoke(agreement):
        revoked.append(agreement)
        authorizer.revoke(agreement)

    tool = DarwinClicker(desk.read, Model(desk, points=[POINT]), step, authorize, run=inline, watch=Hands(),
                         holds=lambda: 0, sleep=nap, front=lambda: 5, revoke=revoke)
    done = await tool({"app": "Wizard", "target": "Next", "max_clicks": 5})
    token = tokens[0]
    assert done.ended == "changed" and done.clicks == 2 and revoked == [token] and token.used == 2
    assert token.covers(CLICK)  # its app, window, area, count and time would still hold: only the revoke ends it
    assert await authorizer("Click", CLICK, repeat=token) == REPEAT_ENDED and len(questions) == 1


async def test_your_input_pauses_the_bridges_run_through_the_real_authorizer():
    authorizer, arbiter, _ = authorizer_for()
    desk = Desk()

    async def step(name, arguments):
        await asyncio.sleep(0)  # the toolkit's call yields to the loop, as a real one does: the question closes
        await desk.step(name, arguments)
        authorizer.step_ended("tool_result", GLOBAL)
        return SimpleNamespace(isError=False, content=[])

    before = arbiter.epoch
    tool = DarwinClicker(desk.read, Model(desk), step, authorizer, run=inline, watch=Hands(after=1),
                         holds=lambda: authorizer.holds, sleep=nap, front=lambda: 5, user_moved=authorizer.user_moved)
    done = await tool({"app": "Wizard", "target": "Next"})
    assert done.ended == "user_input" and done.clicks == 1
    assert arbiter.paused and arbiter.epoch == before + 1 and not arbiter.free


def test_the_area_modes_half_second_grace_counts_input_after_it_and_not_before():
    from openskydive_bridge.watch_click import input_watch

    now, last = [100.0], [None]
    watch = input_watch(lambda: 100.0 if last[0] is None else now[0] - last[0])
    watch._clock = lambda: now[0]  # noqa: SLF001 - a test clock
    watch.started(grace=0.5)
    last[0] = now[0] + 0.4  # your answer's own click, 0.4 s after the loop began
    now[0] += 0.45
    assert not watch.user_active()
    last[0] = now[0] = 100.6  # input 0.6 s after: yours
    assert watch.user_active()
    watch.started()  # the bridge's own grace when none is given: input that follows on from the start
    last[0] = now[0] = now[0] + 0.4
    assert not watch.user_active()
    last[0] = now[0] = now[0] + 0.6  # a gap longer than the chain (hands_off.CHAIN): yours, within the 2 s too
    assert watch.user_active()


async def test_a_new_instruction_through_the_session_ends_the_agreement_at_once():
    """follow_up -> the arbiter's steer -> the jiuwen agent's steer -> Authorizer.revoke_all, with the session's own parts."""
    import asyncio as aio

    from openskydive_bridge.authorizer import Agreement, REPEAT_ENDED
    from openskydive_bridge.jiuwen_agent import JiuwenAgent

    from .test_session import Overlay

    answers, told = [], aio.Event()

    class Agent(JiuwenAgent):
        async def run(self, query, conversation_id, on_event, authorize):  # a run that holds an agreement
            self._authorize = authorize
            self._steering.started()
            token = Agreement("Wizard", (100, 100, 300, 300), 10, float("inf"), window=0)
            answers.append(await authorize("Click Next repeatedly", CLICK, always_ask=True, repeat=token))
            answers.append(await authorize("Click Next", CLICK, repeat=token))
            await told.wait()
            answers.append(await authorize("Click Next", CLICK, repeat=token))
            return "done"

    overlay = Overlay(Agent({}), confirm=False)
    await overlay.start()
    await overlay.until("confirm")
    await overlay.send("answer", task="t1", id=overlay.of("confirm")[0].fields["id"], allow=True)
    async with aio.timeout(2):
        while len(answers) < 2:
            await aio.sleep(0.001)
    await overlay.send("follow_up", task="t1", text="stop clicking")
    told.set()
    await overlay.until("done")
    assert answers == [None, None, REPEAT_ENDED] and not overlay.of("stopped")


async def test_your_input_from_0_6_s_after_the_yes_stops_the_control_mode_with_at_most_one_more_click():
    """The review's probe on the real LoopInput: the loop's own clicks every 0.2 s, then your input from 0.6 s after
    the yes on. With the bridge's 2 s grace and its chain, your input followed on from its clicks and was taken for
    the answer's until 2.44 s (5 more clicks); with the area mode's half second it stops at once."""
    from openskydive_bridge.watch_area import GRACE, WORST_EXTRA_CLICKS
    from openskydive_bridge.watch_click import input_watch

    now, own, yes = [100.0], [float("-inf")], [None]
    sent: list[float] = []

    def idle():
        last = max(own[0], yes[0] or float("-inf"))
        if yes[0] is not None and now[0] >= yes[0] + 0.6:
            last = now[0]  # you keep using the mouse from 0.6 s after the yes on
        return now[0] - last

    class Timed(Desk):
        async def read(self, app, window=None):
            now[0] += 0.1  # the look and the model
            return await super().read(app, window)

        async def step(self, name, arguments):
            sent.append(now[0])
            now[0] += 0.05
            own[0] = now[0]
            return await super().step(name, arguments)

        async def authorize(self, title, code, **keywords):
            answer = await super().authorize(title, code, **keywords)
            if keywords.get("always_ask"):
                yes[0] = now[0]  # the yes is a click of yours
            return answer

    async def wait(seconds):
        now[0] += seconds

    watch = input_watch(idle)
    watch._clock = lambda: now[0]  # noqa: SLF001 - a test clock
    desk = Timed()
    done = await loop(desk, watch=watch, clock=lambda: now[0], sleep=wait)(
        {"app": "Wizard", "target": "Next", "max_clicks": 1000, "max_seconds": 10})
    began = yes[0] + 0.6
    after = [t for t in sent if t >= began]
    assert GRACE == 0.5 and done.ended == "user_input"
    assert len(after) <= WORST_EXTRA_CLICKS, (len(after), round(now[0] - yes[0], 2))
    assert len(sent) - len(after) >= 2  # its own clicks before that were not taken for yours


def test_the_default_click_count_outlasts_the_longest_run_at_the_area_modes_speed():
    # 221 a minute through the app on Linux (and a model that sets max_seconds copies the default count it reads):
    # with the default a run ends at its time, still at a finite count below the cap.
    assert watch_click.MAX_SECONDS / 60 * 221 < watch_click.DEFAULT_CLICKS <= watch_click.MAX_CLICKS
    parsed = watch_click._arguments({"app": "Board", "target": "the lit cell", "max_seconds": 90})
    assert parsed[3] == watch_click.DEFAULT_CLICKS and parsed[2] == 90.0
    assert watch_click._arguments({"app": "Board", "target": "x", "max_clicks": 5000})[3] == watch_click.MAX_CLICKS


# --- On Linux the control mode clicks only with the screen stream, and asks it before every click ------------------

THE_WINDOW = object()  # CoverSource's first frame: the window's own picture, as the driver read it


def shot_of(scene):
    from openskydive_bridge.pixels import decode

    return SimpleNamespace(seq=1, image=decode(scene.frame.data))


class CoverSource:
    """A frame source as the control mode uses it on Linux: a first frame, then ``cover`` and ``window_change``.
    ``during(n)``: called inside the n-th cover read, for what happens while it runs."""

    def __init__(self, covered_after=None, known=True, moved_after=None, first=THE_WINDOW, age=0.0, during=None,
                 change_fails=False):
        self.covered_after, self.known, self.moved_after, self.first = covered_after, known, moved_after, first
        self.age, self.during, self.change_fails = age, during, change_fails
        self.covers = self.changes = 0
        self.closed = False

    def next(self, after, wait):
        return shot_of(NEXT) if self.first is THE_WINDOW else self.first

    def cover(self):
        self.covers += 1
        if self.during is not None:
            self.during(self.covers)
        if not self.known:
            return False, "the helper's read is 0.300 s old", 0.0
        if self.covered_after is not None and self.covers > self.covered_after:
            return True, "another window is over the area (window 0x2c00001: a menu)", 0.0
        return True, None, self.age

    def window_change(self):
        self.changes += 1
        if self.change_fails:
            raise OSError("the helper is gone")
        return "moved" if self.moved_after is not None and self.changes > self.moved_after else None

    def close(self):
        self.closed = True


def opening(*sources):
    """An opener that hands out ``sources`` in turn (a string: why not), and the calls it had."""
    calls, given = [], list(sources)

    def opener(*args):
        calls.append(args)
        return given.pop(0) if len(given) > 1 else given[0]

    return opener, calls


async def test_on_linux_the_control_mode_without_a_screen_stream_does_not_run():
    desk = Desk()
    done = await loop(desk, system="linux")({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and done.clicks == 0 and desk.log == ["probe"]  # not even a look, nor a question
    assert "clicks only with the screen stream" in done.text and done.record["frames"]


async def test_on_linux_the_control_mode_asks_the_stream_about_a_window_over_the_control_before_every_click():
    desk = Desk()
    source = CoverSource()
    opener, calls = opening(source)
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.clicks == 3 and done.ended == "limit_clicks" and source.covers == 3 and source.changes == 3
    assert source.closed and len(calls) == 1
    caption, title, part, area = calls[0]  # the control with its slack, in the picture's pixels, in the picture
    assert area[0] <= POINT[0] <= area[2] and area[1] <= POINT[1] <= area[3]
    assert 0 <= area[0] and 0 <= area[1] and area[2] <= part[0] and area[3] <= part[1]
    assert all("cover_age_ms" in c for c in done.record["cycles"])


async def test_on_linux_a_window_over_the_control_or_an_unreadable_cover_or_a_moved_window_ends_it():
    for source, ended, clicked in ((CoverSource(covered_after=2), "covered", 2),
                                   (CoverSource(known=False), "cover_unknown", 0),
                                   (CoverSource(moved_after=1), "window_changed", 1)):
        desk = Desk()
        opener, _ = opening(source)
        done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 5})
        assert done.ended == ended and done.clicks == clicked == len(clicks(desk)) and source.closed, ended


async def test_on_linux_a_stream_that_cannot_be_had_is_tried_once_more_then_nothing_is_asked():
    from openskydive_bridge.frame_source import Refused
    from openskydive_bridge.watch_area import OPEN_AGAIN

    desk = Desk()
    opener, calls = opening("the screen stream could not start: the helper did not answer in 2 s",
                            "no window in the screen stream's list matches the driver's")
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and done.clicks == 0 and "ask" not in desk.log and len(calls) == 2
    assert "matches the driver's" in done.text and "did not answer" in done.text and OPEN_AGAIN in done.text
    nothing = CoverSource(first=None)  # no first frame: closed, and the second try is the same
    opener, calls = opening(nothing)
    done = await loop(Desk(), system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and "no frame came" in done.text and nothing.closed and len(calls) == 2
    source = CoverSource()  # a first try that fails and a second that works: it runs
    opener, calls = opening("the window moved before the helper started", source)
    done = await loop(Desk(), system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 2})
    assert done.clicks == 2 and len(calls) == 2 and done.record["frames_first"].startswith("the window moved")
    opener, calls = opening(Refused("the screen stream helper follows cover rules 0, this bridge needs 1"))
    done = await loop(Desk(), system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 2})
    assert done.ended == "unsafe" and "cover rules 0" in done.text and len(calls) == 1  # refused: not again


async def test_off_linux_the_control_mode_opens_no_stream():
    for system in ("darwin", "win32"):
        desk = Desk()
        opener, calls = opening(CoverSource())
        done = await loop(desk, system=system, frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 2})
        assert done.clicks == 2 and calls == [], system


def holds(held, now, late):
    if late[0]:
        now[0] += late[0]
        late[0] = 0
    return held[0]


async def test_on_linux_a_pause_your_input_the_time_limit_or_an_old_picture_during_the_cover_read_sends_no_click():
    from openskydive_bridge.watch_click import MAX_AGE

    for what in ("pause", "resumed", "input", "time", "age", "front"):
        now, held, hands, late, app = [100.0], [0], Hands(), [0.0], [5]

        def during(n, what=what, now=now, held=held, hands=hands, late=late, app=app):
            if what == "age" and n >= 2:  # time passes just after each read from the second on (in the
                late[0] = MAX_AGE + 0.1  # first question after it): read again once, then too slow
            elif what == "time" and n == 2:  # just after the second read the 1 s limit is reached; the picture,
                late[0] = MAX_AGE  # exactly MAX_AGE old, is not yet too old
            elif n == 2:  # while the second click's cover read runs
                if what in ("pause", "resumed"):  # paused, and for "resumed" let go again before the read ends:
                    held[0] = 1  # holds only grows, so either way it differs from the start
                elif what == "input":
                    hands.after = 0
                elif what == "front":
                    app[0] = 6

        opener, _ = opening(CoverSource(during=during))
        desk = Desk()
        done = await loop(desk, system="linux", frames=opener, clock=lambda now=now: now[0], watch=hands,
                          front=lambda app=app: app[0],
                          holds=lambda held=held, now=now, late=late: holds(held, now, late))(
            {"app": "Wizard", "target": "Next", "max_clicks": 5, "max_seconds": 1 if what == "time" else 30})
        ended = {"pause": "paused", "input": "user_input", "time": "limit_seconds", "age": "too_slow",
                 "resumed": "paused", "front": "front_changed"}[what]
        assert done.ended == ended and done.clicks == 1 == len(clicks(desk)), (what, done.ended, done.clicks)


async def test_on_linux_a_stream_whose_first_frame_is_another_windows_is_not_used():
    # match_window finds the window by its title and size: another window with both shows other pixels.
    from PIL import ImageOps

    other = shot_of(NEXT)
    other.image = ImageOps.invert(other.image.convert("RGB"))  # same size, a dark page: not the driver's window
    source = CoverSource(first=other)
    opener, calls = opening(source)
    desk = Desk()
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and done.clicks == 0 and "ask" not in desk.log and len(calls) == 2
    assert source.closed and "changed" in done.text


async def test_on_linux_a_cover_read_too_old_is_asked_again_and_twice_too_old_sends_nothing():
    from openskydive_bridge.watch_area import COVER_SEND_MAX

    source = CoverSource(age=COVER_SEND_MAX + 0.02)
    opener, _ = opening(source)
    desk = Desk()
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "cover_unknown" and done.clicks == 0 and clicks(desk) == [] and source.covers == 2


def stepping_clock():
    now = [100.0]
    return now, (lambda: now[0])


async def test_on_linux_a_cover_read_that_grew_old_before_the_send_sends_nothing():
    now, clock = stepping_clock()
    source = CoverSource()
    state = {"after_cover": False}
    source.during = lambda n: state.update(after_cover=True)

    def holds():  # the first thing asked after the cover read: 0.1 s pass there
        if state["after_cover"]:
            state["after_cover"] = False
            now[0] += 0.1
        return 0

    opener, _ = opening(source)
    desk = Desk()
    done = await loop(desk, system="linux", frames=opener, clock=clock, holds=holds)(
        {"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "cover_unknown" and done.clicks == 0 and "s old" in done.text


async def test_on_linux_a_window_check_that_fails_ends_it_as_unsafe():
    source = CoverSource(change_fails=True)
    opener, _ = opening(source)
    desk = Desk()
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and done.clicks == 0 and "OSError" in done.text and source.closed


async def test_on_linux_a_window_over_the_control_says_it_may_be_vayuns_own():
    opener, _ = opening(CoverSource(covered_after=0))
    done = await loop(Desk(), system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "covered" and "Vayun's own bar" in done.text and "area mode" in done.text


async def test_the_reason_a_stream_could_not_be_had_names_no_path_of_this_machine():
    opener, _ = opening("the screen stream could not start: [Errno 2] No such file or directory: "
                        "'/usr/lib/Vayun/bridge/screen-stream-linux/vayun-screen-stream'",
                        "the screen stream could not start: the screen stream helper is not built "
                        "(/home/someone/Vayun/build/native/linux/vayun-screen-stream); run "
                        "scripts/build-screen-stream.sh")
    done = await loop(Desk(), system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "unsafe" and "/usr/lib" not in done.text and "/home/" not in done.text
    assert "scripts/build-screen-stream.sh" in done.text and "No such file" in done.text


@pytest.mark.parametrize("supported, expected", [(False, CLICK), (True, f'computer.click(target={TARGET}, observe="none")')])
async def test_on_windows_the_control_mode_takes_the_control_and_clicks_as_on_macos(monkeypatch, supported, expected):
    monkeypatch.setattr(watch_click, "QUICK_CLICK", True)
    monkeypatch.setattr(driver_options, "supported", lambda: supported)
    desk = Desk()
    done = await loop(desk, system="win32")({"app": "Wizard", "target": "the Next button", "max_clicks": 3})
    assert done.clicks == 3 and desk.log == ["probe", "look", "ask", "look", "let", ("click", expected)] + [
        "look", "let", ("click", expected)] * 2
    assert [code for _, code, _ in desk.asked[1:]] == [expected] * 4  # approval, then each dispatch
    desk = Desk()
    done = await loop(desk, system="win32", watch=Hands(after=1))({"app": "Wizard", "target": "Next", "max_clicks": 5})
    assert done.ended == "user_input" and done.clicks == 1


# --- limits the model makes up ----------------------------------------------------------------------------------

def test_the_limits_are_described_as_the_users_to_give_and_the_region_in_the_windows_own_pixels():
    from openskydive_bridge.watch_click import ONLY_ASKED, offered

    for region in (True, False):
        schema, _, section = offered(region)
        for key in ("max_seconds", "max_clicks"):
            assert ONLY_ASKED in schema["properties"][key]["description"]
        assert "only when\nthe user asked for a limit" in section
    schema, _, section = offered(True)
    assert "not the screen's" in schema["properties"]["region"]["description"]
    assert "(the screenshot whose caption names the window), not the screen's" in section.replace("\n", " ")


@pytest.mark.parametrize("arguments, ended, told", [
    ({"app": "A", "target": "t", "max_clicks": 200}, "limit_clicks", "max_clicks=200"),
    ('{"app": "A", "target": "t", "max_seconds": 12.5}', "limit_seconds", "max_seconds=12.5"),
    ({"app": "A", "target": "t"}, "limit_clicks", None),  # the default ended it: nothing the model made up
    ({"app": "A", "target": "t", "max_clicks": 200}, "limit_seconds", None),  # its count did not end it
    ({"app": "A", "target": "t", "max_clicks": 200}, "absent", None),
    ("not json", "limit_clicks", None),
])
def test_a_limit_is_told_back_only_when_the_model_gave_it_and_the_run_ended_there(arguments, ended, told):
    from openskydive_bridge.watch_click import _given_limit

    assert _given_limit(arguments, ended) == told


async def test_on_linux_the_desktops_own_ui_over_the_control_ends_it_without_the_hint_about_our_bar():
    from openskydive_bridge import shell_ui

    source = CoverSource()
    source.cover = lambda: (True, shell_ui.OVERVIEW, 0.0)
    opener, _ = opening(source)
    desk = Desk()
    done = await loop(desk, system="linux", frames=opener)({"app": "Wizard", "target": "Next", "max_clicks": 3})
    assert done.ended == "covered" and done.clicks == 0 and clicks(desk) == []
    assert "overview" in done.text and "Vayun's own bar" not in done.text


@pytest.mark.parametrize("said, left", [
    (r"the helper C:\Program Files\Vayun\screen-stream.exe failed", "the helper a file failed"),
    (r"not built (C:\Users\Ann Smith\osk\helper.exe); run the build", "not built; run the build"),
    (r"on \\server\share\osk\helper.exe now", "on a file now"),
    ("open /usr/lib/x.so failed", "open a file failed"),
    ("helper file:///home/alice/h failed", "helper file:a file failed"),
    ("ld -L/home/alice/lib failed", "ld -L~/lib failed"),
    ("url http://localhost:8080/home/alice/x now", "url http:a file now"),  # a URL's path goes too: never a name
    ("see https://alice:pw@host/x now", "see https:a file now"),
    ("see https://h/x,/home/alice/secret now", "see https:a file,a file now"),
    ("exit (C:\\Users\\Ann (Work)\\osk\\h.exe) now", "exit now"),
    ("in /home/smith, john/osk/h now", "in a file now"),
])
def test_paths_are_left_out_of_a_reason_with_any_name_in_them(said, left):
    from openskydive_bridge.watch_area import _no_paths

    assert _no_paths(said) == left


# --- what may come while the bridge answers, on every path (the review of #177) ---------------------------------

@pytest.mark.parametrize("what, ended", [("front", "front_changed"), ("age", None), ("input", "user_input"),
                                         ("pause", "paused")])
async def test_without_a_stream_what_comes_while_the_bridge_answers_about_a_click_sends_no_click(what, ended):
    from openskydive_bridge.watch_click import MAX_AGE

    now, app, held, hands = [100.0], [5], [0], Hands()
    desk = Desk(clock=lambda: now[0])
    answered = desk.authorize

    async def authorize(title, code, **keywords):
        answer = await answered(title, code, **keywords)
        if desk.log.count("let") == 2:  # the second click: the bridge answers, and meanwhile
            if what == "front":
                app[0] = 6
            elif what == "age":
                now[0] += MAX_AGE + 0.1
            elif what == "input":
                hands.after = 0
            else:
                held[0] = 1
        return answer

    desk.authorize = authorize
    done = await loop(desk, clock=lambda: now[0], front=lambda: app[0], watch=hands, holds=lambda: held[0])(
        {"app": "Wizard", "target": "Next", "max_clicks": 5})
    if ended is None:  # one picture too old is looked at again: no click on it, the next look goes on
        second = [i for i, entry in enumerate(desk.log) if entry == "let"][1]
        assert desk.log[second + 1] == "look", desk.log
        # the looks after it go on: the limit ends it, one click short of what would have gone with that answer
        assert done.ended == "limit_clicks" and done.clicks == 5 == len(clicks(desk)) == desk.log.count("let") - 1
        return
    assert done.ended == ended and done.clicks == 1 == len(clicks(desk)), (what, done.ended, done.clicks)


async def test_the_pictures_age_counts_the_read_of_the_app_in_front():
    from openskydive_bridge.watch_click import MAX_AGE

    now = [100.0]
    desk = Desk(clock=lambda: now[0])

    def front():  # from the second click on, each read of the app in front takes the picture past MAX_AGE
        if desk.log.count("let") >= 2:
            now[0] += MAX_AGE + 0.1
        return 5

    done = await loop(desk, clock=lambda: now[0], front=front)({"app": "Wizard", "target": "Next", "max_clicks": 5})
    assert done.ended == "too_slow" and done.clicks == 1 == len(clicks(desk)), (done.ended, done.clicks)
