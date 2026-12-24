"""watch_and_click's area mode on Linux: the window's text from screen_text, and every stop still holds.

The Linux driver (computer-use 8f79c0b) gives a window picture with no text lines. Here every look goes through the
bridge's own ``TextFrames`` over a driver that answers as that one does, and the lines come from ``screen_text``
with a recognizer that reads the scene drawn (RapidOCR itself is tested in test_screen_text). The loop is the same
on every system; these hold that nothing in it is lost where the text comes from the bridge instead of the driver.
"""

import asyncio
import sys
import base64
import re
from pathlib import Path
from types import SimpleNamespace

import pytest

from openskydive_bridge import watch_area
from openskydive_bridge.frame_source import WindowChanged
from openskydive_bridge.watch_area import BYPASS_LIMIT, CHECK_DEADLINE, MAX_AGE
from openskydive_bridge.watch_click import TextFrames

from .test_watch_area import SIZE, Hands, Model, Stream, StreamDesk, at, board, clicked, go, loop, moving

_PNG = bytes([137, 80, 78, 71, 13, 10, 26, 10])

@pytest.fixture
def model_decides(monkeypatch):
    """The model points at every target, as it does where the colour alone does not tell."""
    monkeypatch.setattr(watch_area, "only", lambda *args: None)


def _capture_header(width, height):
    """The first 24 bytes of a PNG of width x height: what the check code prints of the driver's capture."""
    return list(_PNG + b"\0\0\0\rIHDR" + width.to_bytes(4, "big") + height.to_bytes(4, "big"))


class LinuxDesk(StreamDesk):
    """As ``StreamDesk``, with looks through ``TextFrames`` over a driver with no text recognition (Linux)."""

    def __init__(self, scenes, ocr_fails_after=None, **kwargs):
        super().__init__(scenes, **kwargs)
        self.recognised, self.ocr_fails_after = 0, ocr_fails_after
        self.follow = None  # a stream whose last frame's scene the driver's reads show (the same screen)
        self.looks = TextFrames(self.call, self.allow, clock=self.clock, recognize=self.recognize)

    async def allow(self, title, code):
        return None

    async def call(self, name, arguments):
        mark = re.search(r"'(OSD_POINT_CHECK_[0-9a-f]+)'", arguments["code"]).group(1)
        self.now += self.read_takes
        scene = self.scenes.pop(0) if len(self.scenes) > 1 else self.scenes[0]
        if self.follow is not None and not self.follow.closed and getattr(self.follow, "shown", None) is not None:
            scene = self.follow.shown
        self.last = self.read_scene = scene  # a stream frame may change ``last`` before the text is read
        frame, _ = board(**scene)
        width, height = scene.get("size", SIZE)
        printed = repr([_capture_header(width * 2, height * 2), [], "Visual text is unavailable on Linux."])
        text = f"Image: window {frame.width}x{frame.height} px\n{frame.caption}\n{mark} {printed}"
        return SimpleNamespace(isError=False, content=[
            {"type": "text", "text": text},
            {"type": "image", "data": base64.b64encode(frame.data).decode(), "mimeType": "image/png"},
        ])

    async def read(self, app, window=None):
        self.windows.append(window)
        return await self.looks(app, window)

    def recognize(self, image):
        """The scene's lines where they are drawn, in the picture's pixels (the window's part, no rulers)."""
        scene = self.read_scene
        assert image.size == scene.get("size", SIZE)
        self.recognised += 1
        if self.ocr_fails_after is not None and self.recognised > self.ocr_fails_after:
            raise RuntimeError("the engine stopped")
        return {"source": "linuxRapidOCR", "status": "complete", "language": None, "truncated": False,
                "lines": [{"text": text, "rect": {"x": x - 20, "y": y - 6, "width": 40, "height": 12}}
                          for text, x, y in scene.get("lines", ())]}


def test_on_linux_it_clicks_with_the_text_read_by_the_bridge():
    desk = LinuxDesk(moving(6))
    done = go(loop(desk), most=5)
    assert done.clicks == 5 and desk.recognised >= 2


def test_on_linux_new_words_in_the_area_stop_it_and_a_changing_score_does_not():
    desk = LinuxDesk([{"lit": (2, 3), "lines": [("Score 0", 200, 410)]}, {"lit": (4, 4), "lines": [("Score 1", 200, 410)]},
                      {"lit": (5, 1), "lines": [("Score 2", 200, 410)]},
                      {"lit": (6, 2), "lines": [("Score 3", 200, 410), ("Game over", 260, 300)]}])
    done = go(loop(desk))
    assert done.ended == "new_text" and done.clicks == 2 and "'game over'" in done.text


def test_on_linux_a_text_recognition_that_fails_is_never_taken_for_no_words():
    desk = LinuxDesk(moving(10), ocr_fails_after=2)
    done = go(loop(desk))
    assert done.ended != "max_clicks" and done.clicks <= 1
    assert "text recognition failed" in done.text


def test_on_linux_new_words_are_found_by_the_background_read_while_frames_come_from_the_stream():
    desk = LinuxDesk([{"lit": (2, 3)}] * 2 + [{"lit": (2, 3), "lines": (("Game over", 260, 260),)}], click_takes=0.3)
    stream = Stream(desk, [{"lit": (2, 3)}] + moving(40, start=3))
    done = go(loop(desk, frames=stream.open))
    assert done.ended == "new_text" and "game over" in done.text and stream.closed


class CoveredStream(Stream):
    """The X11 helper's word for a window with another one over it (``screen_stream.window_change``)."""

    def window_change(self):
        return "another window is over it" if self.calls >= self.change_after else None


def test_on_linux_a_window_over_the_target_ends_it_before_the_next_click():
    desk = LinuxDesk([{"lit": (2, 3)}])
    stream = CoveredStream(desk, [{"lit": (2, 3)}] + moving(6, start=3), change_after=3)
    done = go(loop(desk, frames=stream.open))
    assert done.ended == "window_changed" and "another window is over it" in done.text and stream.closed
    assert done.clicks == 3


def test_on_linux_a_frame_older_than_max_age_is_not_clicked():
    desk = LinuxDesk([{"lit": (2, 3)}])
    stream = Stream(desk, [{"lit": (2, 3)}] + moving(6, start=3), age=MAX_AGE + 0.05)
    done = go(loop(desk, frames=stream.open))
    assert done.ended == "too_slow" and clicked(desk) == [at(2, 3)]


def test_on_linux_your_input_stops_it():
    moved = []
    desk = LinuxDesk(moving(10))
    done = go(loop(desk, hands=Hands(after=2), moved=lambda: moved.append(1)))
    assert done.ended == "user_input" and done.clicks == 2 and moved == [1]


# --- Linux with a screen stream: the checks read its frames, the driver's read goes on beside them --------------------


class Reader:
    """The loop's look (``TextFrames`` in the bridge) with the text recognition the stream checks use."""

    def __init__(self, desk, recognize):
        self.desk, self.recognize = desk, recognize

    async def __call__(self, app, window=None, settle=True):  # settle=False: Windows' background check
        return await self.desk.read(app, window)


class TitledStream(Stream):
    """A Linux stream: its window's X11 title (``area_stream.x11_title``), and the text of the scene it showed last."""

    def __init__(self, desk, frames, titles=None, ocr_takes=0.0, **kwargs):
        super().__init__(desk, frames, **kwargs)
        self.titles, self.ocr_takes, self.read_titles, self.recognised = list(titles or []), ocr_takes, 0, 0

    def next(self, after, wait):
        shot = super().next(after, wait)
        if not isinstance(shot, (str, type(None))):
            self.shown = self.desk.last  # the frame's own scene (a driver read may set ``last`` later)
        return shot

    def title(self):
        self.read_titles += 1
        return self.titles.pop(0) if len(self.titles) > 1 else (self.titles[0] if self.titles else "Board")

    def recognize(self, image):
        self.recognised += 1
        self.desk.now += self.ocr_takes
        assert image.size == SIZE  # the window's part of the frame, no rulers
        return {"source": "linuxRapidOCR", "status": "complete", "language": None, "truncated": False,
                "lines": [{"text": text, "rect": {"x": x - 20, "y": y - 6, "width": 40, "height": 12}}
                          for text, x, y in self.shown.get("lines", ())]}


def streamed(desk, stream, system="linux", follow=True, **kwargs):
    """The loop over ``stream``; ``follow``: the driver's reads show the stream's last frame (one screen)."""
    desk.follow = stream if follow else None
    return loop(desk, frames=stream.open, read=Reader(desk, stream.recognize), system=system, **kwargs)


def test_on_linux_with_a_stream_its_frames_are_checked_and_the_driver_is_read_beside_them():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3))
    done = go(streamed(desk, stream), most=12)
    assert done.clicks == 12 and done.record["checks_from"] == "stream, with the driver beside it"
    assert stream.recognised >= 2 and stream.read_titles >= 2
    kinds = [c.get("from", "driver") for c in done.record["checks"]]
    assert "stream" in kinds and "driver" in kinds  # both sources, every CHECK_EVERY
    assert all(c["age_ms"] <= MAX_AGE * 1000 for c in done.record["checks"] if c.get("from") == "stream")


def test_on_linux_new_words_in_a_stream_frame_stop_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(4, start=3)
                          + [{**scene, "lines": (("Game over", 260, 260),)} for scene in moving(20, start=7)])
    done = go(streamed(desk, stream))
    assert done.ended == "new_text" and "game over" in done.text and stream.closed
    assert done.record["cycles"][-1].get("by_check") == "stream"


def test_on_linux_a_new_title_of_the_streamed_window_stops_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(300, start=3), titles=["Board", "Board", "Bank login"])
    done = go(streamed(desk, stream))
    assert done.ended in ("window_changed", "sources_disagree") and "title" in done.text and stream.closed


def test_on_linux_a_title_that_cannot_be_read_stops_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), titles=[None])
    done = go(streamed(desk, stream))
    assert done.ended == "window_changed"


def test_on_linux_a_stream_check_whose_frame_is_older_than_max_age_when_read_fails_and_stops_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), ocr_takes=MAX_AGE + 0.05)
    done = go(streamed(desk, stream))
    assert done.ended == "no_picture" and "s old" in done.text


class OnceSlowStream(TitledStream):
    """Its ``slow``-th text check takes past MAX_AGE (the machine was busy), every other one 0.1 s; ``ends`` keeps,
    for each text read, when it ended and whether it was the slow one. ``hold_recheck``: the check of a newer frame
    after the slow one stays unfinished for that many of the loop's turns; ``passed_at`` is when it finished."""

    def __init__(self, desk, frames, slow=(2,), hold_recheck=0, **kwargs):
        super().__init__(desk, frames, **kwargs)
        self.slow, self.ends, self.hold_recheck, self.passed_at, self.last = set(slow), [], hold_recheck, None, None

    def recognize(self, image):
        late = self.recognised + 1 in self.slow
        self.ocr_takes = MAX_AGE + 0.2 if late else 0.1
        out = super().recognize(image)
        self.ends.append((self.desk.now, late))
        self.last = "text"
        return out

    def title(self):
        self.last = "title"
        return super().title()

    def is_recheck(self, function):
        """A stream check reads the text, then the title (a cross-check the other way round): the first one after
        the slow one, at its title."""
        return (function == self.title and self.last == "text" and self.passed_at is None and len(self.ends) > 1
                and any(late for _, late in self.ends[:-1]) and not self.ends[-1][1])

    async def run(self, function, *args):
        if self.is_recheck(function):
            for _ in range(self.hold_recheck):
                await asyncio.sleep(0)
            out = function(*args)
            self.passed_at = self.desk.now
            return out
        return function(*args)


class ClockedDesk(LinuxDesk):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.click_times = []

    async def step(self, name, arguments):
        self.click_times.append(self.now)
        return await super().step(name, arguments)


def test_on_linux_one_stream_check_late_for_its_age_alone_is_put_aside_and_no_click_goes_until_a_newer_one_passes():
    # The late check ends while no read by the driver runs beside the stream (whose own hold would stop a click),
    # and the newer frame's check stays unfinished for a few of the loop's turns: only the hold for it stops a click.
    desk = ClockedDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = OnceSlowStream(desk, [{"lit": (2, 3)}] + moving(60, start=3), slow=(5,), hold_recheck=4)
    done = go(streamed(desk, stream, run=stream.run), most=20)
    assert stream.passed_at is not None
    late_at = next(t for t, late in stream.ends if late)
    assert not [t for t in desk.click_times if late_at < t < stream.passed_at]
    assert done.clicks == 20 and done.ended == "limit_clicks" and done.record["stale_checks"] == 1  # it went on
    assert [t for t in desk.click_times if t > stream.passed_at]  # and clicks again once it passed


def test_on_linux_stream_checks_late_in_a_row_still_end_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = OnceSlowStream(desk, [{"lit": (2, 3)}] + moving(60, start=3), slow=(2, 3))
    done = go(streamed(desk, stream))
    assert done.ended == "no_picture" and "s old" in done.text and done.record["stale_checks"] == 1


def test_on_linux_frames_older_than_max_age_still_end_it_as_too_slow_with_the_stream():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), age=MAX_AGE + 0.05)
    done = go(streamed(desk, stream))
    assert done.ended == "too_slow" and clicked(desk) == [at(2, 3)] and len(done.record["cycles"]) <= 5


def test_on_linux_a_late_stream_check_that_read_new_words_ends_it_though_it_is_late():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = OnceSlowStream(desk, [{"lit": (2, 3)}] + moving(4, start=3)
                            + [{**scene, "lines": (("Game over", 260, 260),)} for scene in moving(30, start=7)],
                            slow=range(2, 40))
    done = go(streamed(desk, stream))
    assert done.ended == "new_text" and "game over" in done.text and "stale_checks" not in done.record


def test_on_linux_a_stream_check_that_fails_is_never_a_pass():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3))

    def broken(image):
        raise RuntimeError("the engine stopped")

    stream.recognize = broken
    done = go(streamed(desk, stream))
    assert done.ended == "no_picture" and "check of the stream's frame failed" in done.text


def test_on_linux_new_words_the_driver_reads_beside_the_stream_stop_it_though_the_stream_shows_none():
    desk = LinuxDesk([{"lit": (2, 3)}] * 2 + [{"lit": (2, 3), "lines": (("Game over", 260, 260),)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(300, start=3))
    done = go(streamed(desk, stream, follow=False))
    assert done.ended == "new_text" and "game over" in done.text and done.record["cycles"][-1].get("by_check") is True


def test_on_linux_a_driver_read_beside_the_stream_that_fails_stops_it():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3, ocr_fails_after=2)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(40, start=3))
    done = go(streamed(desk, stream))
    assert done.ended == "no_picture" and "text recognition failed" in done.text


class StalledDriverDesk(LinuxDesk):
    """A driver whose reads after the first ``answers`` never finish."""

    def __init__(self, scenes, answers, **kwargs):
        super().__init__(scenes, **kwargs)
        self.answers = answers

    stalled_at = None

    async def call(self, name, arguments):
        self.answers -= 1
        if self.answers < 0:
            self.stalled_at = self.now
            await asyncio.Event().wait()
        return await super().call(name, arguments)

    async def step(self, name, arguments):
        self.sent_at = [*getattr(self, "sent_at", []), self.now]
        return await super().step(name, arguments)


def test_on_linux_a_driver_that_stops_answering_beside_the_stream_stops_it_within_the_bypass_limit():
    desk = StalledDriverDesk([{"lit": (2, 3)}], answers=2, click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(3000, start=3))
    done = go(streamed(desk, stream), most=3000, seconds=60)
    assert done.ended == "driver_timeout" and f"{BYPASS_LIMIT:g} s" in done.text
    assert done.record["seconds"] <= BYPASS_LIMIT + 1.5  # from the last read that finished, one cycle and a click
    # no click while the driver's read was in flight: the driver takes one call at a time, so it would wait
    assert desk.sent_at and max(desk.sent_at) <= desk.stalled_at


def test_on_linux_a_stream_that_stops_mid_task_ends_it_and_the_driver_is_not_read_instead():
    # The driver's picture there is the window's own pixels under any other window: no cover check would be left.
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(8, start=3), click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(3, start=3) + ["the screen stream stopped: gone"])
    done = go(streamed(desk, stream), most=6)
    assert done.ended == "unsafe" and "the screen stream stopped: gone" in done.text and stream.closed
    assert 0 < done.clicks < 6 and all(c.get("source") == "frames" for c in done.record["cycles"]
                                       if "read_to_click_ms" in c)


def test_on_macos_and_windows_a_stream_that_stops_leaves_the_driver_every_cycle_with_its_own_checks():
    for system in ("darwin", "win32"):
        desk = LinuxDesk([{"lit": (2, 3)}] + moving(8, start=3), click_takes=0.3)
        stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(3, start=3) + ["the screen stream stopped: gone"])
        done = go(streamed(desk, stream, system=system), most=6)
        assert done.clicks == 6 and done.record["frames_stopped"] == "the screen stream stopped: gone", system
        assert [c.get("source", "driver") for c in done.record["cycles"]][-1] == "driver", system


class FailingChangeStream(TitledStream):
    """A source whose window check raises after a few calls (a helper that died between frames)."""

    def window_change(self):
        if self.calls >= 3:
            raise OSError("the helper is gone")
        return None


def test_on_linux_a_window_check_that_fails_mid_task_ends_it_without_the_driver():
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(8, start=3), click_takes=0.3)
    stream = FailingChangeStream(desk, [{"lit": (2, 3)}] + moving(8, start=3))
    done = go(streamed(desk, stream), most=8)
    assert done.ended == "unsafe" and "the frame source failed (OSError)" in done.text and stream.closed
    assert 0 < done.clicks < 8 and all(c.get("source") == "frames" for c in done.record["cycles"]
                                       if "read_to_click_ms" in c)


class SlowModel(Model):
    """A model that takes 0.35 s: the check's deadline passes between a cycle's top and its click."""

    def locate(self, image, description):
        self.desk.now += 0.35
        return super().locate(image, description)


def test_on_linux_a_stream_check_late_past_the_deadline_drops_the_stream_and_ends_it(model_decides):
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(30, start=3), click_takes=0.02)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(40, start=3))

    began, sent = [], []

    async def run(function, *args):
        if function == stream.recognize:  # the stream's text check never finishes
            began.append(desk.now)
            await asyncio.Event().wait()
        return function(*args)

    step = desk.step

    async def timed(name, arguments):
        sent.append(desk.now)
        return await step(name, arguments)

    desk.step = timed
    done = go(streamed(desk, stream, run=run, model=SlowModel), most=14)
    assert len(began) == 1
    frames_sent = [s for s, c in zip(sent, [c for c in done.record["cycles"] if "read_to_click_ms" in c])
                   if c.get("source") == "frames"]
    asked = began[0] - 0.35  # the check is asked for at the cycle's look, and begins to read after the model
    assert frames_sent and max(frames_sent) <= asked + CHECK_DEADLINE  # none from a frame once it was late
    assert done.record["frames_stopped"] == (f"the background check of the stream of the window took over "
                                             f"{CHECK_DEADLINE:g} s")
    assert done.ended == "unsafe" and done.clicks < 14 and stream.closed  # the driver does not take over on Linux
    assert all(c.get("source") == "frames" for c in done.record["cycles"] if "read_to_click_ms" in c)


def test_on_macos_and_windows_a_stream_that_reads_titles_changes_nothing():
    for system in ("darwin", "win32"):
        desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
        stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), titles=["Bank login"])
        done = go(streamed(desk, stream, system=system), most=10)
        assert done.clicks == 10 and "checks_from" not in done.record, system
        assert stream.recognised == 0 and stream.read_titles == 0, system
        assert all("from" not in c for c in done.record.get("checks", [])), system


def test_without_text_recognition_a_linux_stream_keeps_the_driver_checks():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), titles=["Bank login"])
    done = go(loop(desk, frames=stream.open, system="linux"), most=10)
    assert done.clicks == 10 and "checks_from" not in done.record and stream.read_titles == 0


class CoveringFrames(TitledStream):
    """A stream whose frame records that another window came over the window (``area_stream.WindowStream.next``)."""

    def __init__(self, desk, frames, covered_at, **kwargs):
        super().__init__(desk, frames, **kwargs)
        self.covered_at = covered_at

    def next(self, after, wait):
        if self.calls >= self.covered_at:
            self.calls += 1
            return WindowChanged("a frame was taken after this: another window is over it")
        return super().next(after, wait)


def test_on_linux_a_frame_taken_with_a_window_over_it_ends_it_and_the_driver_is_never_read_instead():
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(10, start=3), click_takes=0.3)
    stream = CoveringFrames(desk, [{"lit": (2, 3)}] + moving(30, start=3), covered_at=4)
    done = go(streamed(desk, stream))
    assert done.ended == "window_changed" and "another window is over it" in done.text and stream.closed
    assert all(c.get("source") == "frames" for c in done.record["cycles"][1:] if "read_to_click_ms" in c)


def test_on_macos_a_frame_taken_after_a_window_change_still_leaves_the_driver_every_cycle_as_before():
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(10, start=3), click_takes=0.3)
    stream = CoveringFrames(desk, [{"lit": (2, 3)}] + moving(30, start=3), covered_at=4)
    done = go(streamed(desk, stream, system="darwin"), most=6)
    assert done.record["frames_stopped"] == "a frame was taken after this: another window is over it"


# --- The driver's read held against the stream (review of #127) -----------------------------------------------------


def test_on_linux_a_stream_that_shows_other_pictures_than_the_drivers_stops_it():
    """A stream stuck on an old run of frames, with fresh times: the driver's picture matches none of them."""
    desk = LinuxDesk([{"lit": (2, 3)}] * 2 + moving(400, start=20), click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(400, start=3))
    done = go(streamed(desk, stream, follow=False), most=400, seconds=60)
    assert done.ended == "sources_disagree" and "stream frames" in done.text and stream.closed


def test_on_linux_stream_text_that_comes_back_empty_while_the_driver_reads_the_words_stops_it():
    words = {"lines": (("Level one", 260, 120),)}
    desk = LinuxDesk([{"lit": (2, 3), **words}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3), **words}] + [{**s, **words} for s in moving(300, start=3)])
    read = stream.recognize

    def empty(image):  # the stream's text recognition sees nothing (the driver's still reads the words)
        found = read(image)
        return {**found, "lines": []}

    stream.recognize = empty
    done = go(streamed(desk, stream), most=300, seconds=60)
    assert done.ended == "sources_disagree" and "words in the area differ" in done.text


def test_on_linux_a_title_read_that_raises_stops_it():
    from openskydive_bridge.x11 import X11Error

    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(300, start=3))

    def broken():
        raise X11Error("the connection to the X server was lost")

    stream.title = broken
    done = go(streamed(desk, stream))
    assert done.ended == "no_picture" and "X11Error" in done.text


def test_on_linux_a_check_that_finished_during_the_model_is_handled_before_the_click():
    desk = LinuxDesk([{"lit": (2, 3)}], click_takes=0.3)
    over = [{**scene, "lines": (("Game over", 260, 120),)} for scene in moving(100, start=8)]
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(5, start=3) + over)

    began = []

    async def run(function, *args):  # the check runs, and finishes, while the model does
        if function == stream.recognize and stream.shown.get("lines"):
            began.append(len(desk.log))
        elif function not in (stream.recognize, stream.title):
            for _ in range(5):
                await asyncio.sleep(0)
        return function(*args)

    done = go(streamed(desk, stream, run=run, follow=False))
    assert done.ended == "new_text" and began and done.record["cycles"][-1].get("by_check") == "stream"
    assert len(desk.log) == began[0]  # no click once the check that found the words had begun


class TimedHands(Hands):
    """Your input from ``desk.now`` >= ``at`` on (None: not yet set)."""

    def __init__(self, desk, at=None):
        super().__init__()
        self.desk, self.at = desk, at

    def user_active(self):
        return self.at is not None and self.desk.now >= self.at


def test_on_linux_your_input_while_clicks_wait_for_the_drivers_read_stops_it():
    class Desk(StalledDriverDesk):
        async def call(self, name, arguments):
            if self.answers <= 0 and hands.at is None:
                hands.at = self.now + 0.5  # your move half a second into the held read
            return await super().call(name, arguments)

    desk = Desk([{"lit": (2, 3)}], answers=2, click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(3000, start=3))
    hands = TimedHands(desk)
    done = go(streamed(desk, stream, hands=hands), most=3000, seconds=60)
    assert done.ended == "user_input" and max(desk.sent_at) <= hands.at


class SerialDesk(LinuxDesk):
    """A driver that takes one call at a time, a read taking 0.8 s (the Linux driver, 12-18)."""

    def __init__(self, scenes, hands, **kwargs):
        super().__init__(scenes, **kwargs)
        self.lock, self.reads, self.hands = asyncio.Lock(), 0, hands

    async def call(self, name, arguments):
        async with self.lock:
            self.reads += 1
            if self.reads >= 3 and self.hands.at is None:  # the first read beside the stream
                self.hands.at = self.now + 0.4
            for _ in range(20):
                self.now += 0.04
                await asyncio.sleep(0)
            return await super().call(name, arguments)

    async def step(self, name, arguments):
        async with self.lock:
            return await super().step(name, arguments)


class MoveHands(TimedHands):
    """A pointer move at ``at``: hidden when it comes while a click is in flight (the click moves the pointer
    after it, and where the click leaves it is taken as the loop's)."""

    def __init__(self, desk):
        super().__init__(desk)
        self.since, self.hidden = None, False

    def acting(self):
        self.since = self.desk.now

    def acted(self):
        if self.at is not None and self.since < self.at <= self.desk.now:
            self.hidden = True
        self.since = None
        self.clicks += 1

    def user_active(self):
        return super().user_active() and not self.hidden and self.since is None


def test_on_linux_a_pointer_move_during_the_drivers_read_is_not_hidden_by_a_click_waiting_for_it():
    """The 12-18 desktop run: 4 of 7 moves were missed while clicks waited for the driver's read."""
    hands = MoveHands(None)
    desk = SerialDesk([{"lit": (2, 3)}], hands, click_takes=0.02)
    hands.desk = desk
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(3000, start=3))
    done = go(streamed(desk, stream, hands=hands), most=3000, seconds=60)
    assert done.ended == "user_input" and not hands.hidden


def test_on_linux_driver_text_that_comes_back_empty_while_the_stream_reads_the_words_stops_it():
    words = {"lines": (("Level one", 260, 120),)}

    class Desk(LinuxDesk):
        def recognize(self, image):  # the driver's picture's text comes back empty after the first two reads
            found = super().recognize(image)
            return {**found, "lines": []} if self.recognised > 2 else found

    desk = Desk([{"lit": (2, 3), **words}], click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3), **words}] + [{**s, **words} for s in moving(300, start=3)])
    done = go(streamed(desk, stream), most=300, seconds=60)
    assert done.ended == "sources_disagree" and "words in the area differ" in done.text


def test_on_linux_a_title_that_changed_by_the_time_the_drivers_read_ended_stops_it_at_once():
    class Desk(LinuxDesk):
        async def call(self, name, arguments):
            result = await super().call(name, arguments)
            if self.reads_done == 2:  # the first read beside the stream: the title changes as it ends
                stream.titles = ["Bank login"]
                self.changed_at = len(self.log)
            self.reads_done += 1
            return result

    desk = Desk([{"lit": (2, 3)}], click_takes=0.3)
    desk.reads_done = 0
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(300, start=3))
    done = go(streamed(desk, stream))
    assert done.ended == "sources_disagree" and "title" in done.text
    assert len(desk.log) == desk.changed_at  # no click once the title changed


def test_on_linux_a_title_that_cannot_be_read_as_the_drivers_read_ends_stops_it():
    from openskydive_bridge.x11 import X11Error

    def broken():
        raise X11Error("the connection to the X server was lost")

    class Desk(LinuxDesk):
        async def call(self, name, arguments):
            result = await super().call(name, arguments)
            if self.reads_done == 2:  # the first read beside the stream: the title read fails as it ends
                stream.title = broken
                self.failed_at = len(self.log)
            self.reads_done += 1
            return result

    desk = Desk([{"lit": (2, 3)}], click_takes=0.3)
    desk.reads_done = 0
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(300, start=3))
    done = go(streamed(desk, stream))
    assert done.ended == "sources_disagree" and "title could not be read (X11Error)" in done.text
    assert len(desk.log) == desk.failed_at


class CoverTellingStream(TitledStream):
    """A Linux stream that says before each click what is over the area (``area_stream.X11WindowStream.cover``):
    ``covers`` in turn ((known, why, age)), the last kept."""

    def __init__(self, desk, frames, covers, **kwargs):
        super().__init__(desk, frames, **kwargs)
        self.covers, self.asked = list(covers), 0

    def cover(self):
        self.asked += 1
        return self.covers[min(self.asked, len(self.covers)) - 1]


def test_on_linux_with_a_stream_the_cover_is_read_before_every_click_and_a_window_over_the_area_stops_it():
    over = "another window is over the area (a menu, a tooltip or any window above it)"
    desk = ClockedDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = CoverTellingStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), [(True, None, 0.01)] * 3
                                + [(True, over, 0.0)])
    done = go(streamed(desk, stream))
    assert done.ended == "covered" and over in done.text and stream.closed
    assert done.clicks == 3 and len(desk.click_times) == 3 and stream.asked == 4  # asked before every click
    assert "cover_ms" in done.record["cycles"][-1]


def test_on_linux_a_window_that_came_over_the_area_after_the_helpers_read_and_before_the_click_gets_no_click():
    """The helper's newest read said nothing was over the area, but began longer than COVER_SEND_MAX before the
    click: a window that came over since then would not show in it. The loop asks again; the newer read sees the
    window, and that click is not sent."""
    from openskydive_bridge.watch_area import COVER_SEND_MAX

    over = "another window is over the area (a menu, a tooltip or any window above it)"
    desk = ClockedDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = CoverTellingStream(desk, [{"lit": (2, 3)}] + moving(30, start=3),
                                [(True, None, 0.01)] * 2 + [(True, None, COVER_SEND_MAX + 0.02), (True, over, 0.0)])
    done = go(streamed(desk, stream))
    assert done.ended == "covered" and done.clicks == 2 and len(desk.click_times) == 2
    assert done.record["cycles"][-1].get("cover_again") and stream.asked == 4


def test_on_linux_a_stream_refused_for_its_helpers_cover_rules_ends_the_area_mode_without_the_driver():
    # The driver's picture is the window's own pixels: read every cycle instead, a window over the area would not
    # show and the clicks would go on. A helper that follows other cover rules (area_stream) ends it.
    from openskydive_bridge.frame_source import Refused

    desk = LinuxDesk(moving(10))
    opened = []

    def refuse(*args):
        opened.append(args)
        return Refused("the screen stream helper follows cover rules 0, this bridge needs 1: rebuild it")

    done = go(loop(desk, frames=refuse, system="linux"))
    assert opened and done.ended == "unsafe" and done.clicks == 0 and clicked(desk) == []
    assert "cover rules 0" in done.text and "over the area" in done.text
    # Off Linux, a plain "not used" reason still leaves the driver every cycle.
    desk = LinuxDesk(moving(4))
    done = go(loop(desk, frames=lambda *args: "the screen stream could not start: no helper", system="darwin"))
    assert done.ended != "unsafe" and done.clicks > 0


# --- On Linux the area mode clicks only with the screen stream: every way of not having it ends it -----------------

def test_on_linux_without_a_frame_source_the_area_mode_does_not_run_and_says_how_to_get_one(monkeypatch, tmp_path):
    from openskydive_bridge import screen_stream

    monkeypatch.setenv("DISPLAY", ":0")
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    monkeypatch.setenv("XDG_SESSION_TYPE", "x11")
    monkeypatch.delenv(screen_stream.ENV, raising=False)
    monkeypatch.setattr(screen_stream, "helper_path", lambda system=None: tmp_path / "nowhere" / "helper")
    desk = LinuxDesk(moving(6))
    done = go(loop(desk, system="linux"), most=3)  # in a checkout: how to build it, and to restart
    assert done.ended == "unsafe" and done.clicks == 0 and clicked(desk) == []
    assert "clicks only with the screen stream" in done.text and "scripts/build-screen-stream.sh" in done.text
    assert "restart Vayun" in done.text and str(tmp_path) not in done.text  # no path of this machine
    assert all(keywords.get("probe") for *_, keywords in desk.asked)  # ends before the question to you
    installed = tmp_path / "usr" / "lib" / "Vayun" / "bridge" / "openskydive_bridge" / "screen_stream.py"
    monkeypatch.setattr(screen_stream, "__file__", str(installed))  # the .deb's bridge: no native sources beside it
    done = go(loop(LinuxDesk(moving(6)), system="linux"), most=3)
    assert done.ended == "unsafe" and "reinstall Vayun" in done.text and "scripts/" not in done.text
    monkeypatch.setattr(screen_stream, "helper_path", lambda system=None: Path(sys.executable))  # there since
    done = go(loop(LinuxDesk(moving(6)), system="linux"), most=3)
    assert done.ended == "unsafe" and "restart Vayun to use it" in done.text


def test_on_linux_a_stream_that_cannot_be_opened_or_used_ends_it_before_any_click():
    from openskydive_bridge.watch_area import OPEN_AGAIN

    def raising(*args):
        raise RuntimeError("no helper process")

    cases = [
        (lambda *args: "no window in the screen stream's list matches the driver's", "no window"),  # no match
        (lambda *args: "the screen stream could not start: the helper did not answer in 2 s", "did not answer"),
        (lambda *args: "the window moved before the helper started", "moved before"),
        (raising, "could not open (RuntimeError)"),
    ]
    for opener, words in cases:
        desk = LinuxDesk(moving(6))
        done = go(loop(desk, frames=opener, system="linux"), most=3)
        assert done.ended == "unsafe" and done.clicks == 0 and clicked(desk) == [], words
        assert words in done.text and OPEN_AGAIN in done.text, done.text
    # A first frame that does not agree with the driver's picture: the stream is closed and nothing is clicked.
    desk = LinuxDesk([{"lit": (2, 3)}] * 2 + moving(4, start=3))
    stream = Stream(desk, [{"lit": None}])
    done = go(loop(desk, frames=stream.open, system="linux"), most=3)
    assert done.ended == "unsafe" and done.clicks == 0 and stream.closed
    assert "does not show in the source" in done.text  # the first try's reason, as the second's differs
    assert done.record["frames_first"].startswith("not used")


def test_on_linux_a_first_open_that_fails_is_tried_once_more_with_the_same_checks():
    desk = LinuxDesk([{"lit": (2, 3)}] + moving(8, start=3), click_takes=0.3)
    stream = TitledStream(desk, [{"lit": (2, 3)}] + moving(8, start=3))
    tries = []

    def opener(*args):
        tries.append(args)
        return "the window moved before the helper started" if len(tries) == 1 else stream.open(*args)

    desk.follow = stream
    done = go(loop(desk, frames=opener, read=Reader(desk, stream.recognize), system="linux"), most=4)
    assert len(tries) == 2 and tries[0] == tries[1] and done.clicks == 4
    assert done.record["frames_first"] == "the window moved before the helper started"
    assert done.record["frames"] == "used"


class DuringCoverStream(CoverTellingStream):
    """``during(n)`` runs inside the n-th cover read: what comes while it runs (it can take up to COVER_WAIT)."""

    def __init__(self, desk, frames, during, **kwargs):
        super().__init__(desk, frames, [(True, None, 0.0)], **kwargs)
        self.during = during

    def cover(self):
        said = super().cover()
        self.during(self.asked)
        return said


def test_on_linux_another_app_in_front_after_the_cover_read_gets_no_click():
    app = [5]
    desk = ClockedDesk([{"lit": (2, 3)}], click_takes=0.3)
    stream = DuringCoverStream(desk, [{"lit": (2, 3)}] + moving(30, start=3),
                               lambda n: app.__setitem__(0, 6) if n == 3 else None)
    done = go(streamed(desk, stream, front=lambda: app[0]))
    assert done.ended == "front_changed" and done.clicks == 2 and len(desk.click_times) == 2


def test_on_linux_the_time_limit_reached_during_the_cover_read_gets_no_click():
    # The first cover read in the last 0.4 s of a 3 s run lasts until just past the limit (the run began before the
    # first read): the limit passes during it, the picture still well under MAX_AGE old.
    desk = ClockedDesk([{"lit": (2, 3)}], click_takes=0.3)
    first, slow = [], [True]

    def during(n):
        first.append(desk.now) if not first else None
        if slow[0] and desk.now - first[0] >= 2.6:
            slow[0] = False
            slow.append(first[0] + 3.01 - desk.now)
            desk.now = first[0] + 3.01

    stream = DuringCoverStream(desk, [{"lit": (2, 3)}] + moving(30, start=3), during)
    done = go(streamed(desk, stream), seconds=3)
    assert done.ended == "limit_seconds" and not slow[0] and done.clicks == len(desk.click_times)
    assert slow[1] <= 0.41 and all(t < first[0] + 3 for t in desk.click_times)  # none after the slow read
