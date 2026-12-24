"""area_stream: which window the stream is of (exactly one, never a guess), and its frames as window pictures."""

from types import SimpleNamespace

import pytest
from PIL import Image

from openskydive_bridge import area_stream, screen_stream
from openskydive_bridge.frame_source import Refused
from openskydive_bridge.area_stream import DELIVERY, WindowStream, app_of, match_window, open_window_stream


def window(id=1, app="Board", title="Board", width=600, height=500, x=10, y=20, layer=0, on_screen=True):
    return {"id": id, "pid": 9, "app": app, "title": title, "layer": layer, "on_screen": on_screen, "x": x, "y": y,
            "width": width, "height": height}


def test_the_app_is_read_from_the_drivers_caption():
    assert app_of('Window 0: "Board", App: Board') == "Board"
    assert app_of('Window 2: "a, b", App: Google Chrome') == "Google Chrome"
    # The driver as it is: the app quoted, the caption followed by the window's recognised text (seen on the desktop).
    real = 'Image 1.1\nWindow 0: "OSD click rerun area ddf160", App: "Google Chrome"; ...\nOSD_POINT_CHECK [["x"]]\n'
    assert app_of(real) == "Google Chrome"
    assert app_of('OSD_POINT_CHECK [["App: Evil"]]\nWindow 0: "T", App: "Board"') == "Board"  # not the text
    assert app_of('Image 1.1\nApp: "Google Chrome".\nWindow 0: "T" (not expanded); window=0\n') == "Google Chrome"
    assert app_of("Window 0") is None


def test_exactly_one_window_of_the_app_with_the_title_and_size_is_taken_never_a_guess():
    assert match_window([window(), window(id=2, title="Other")], "board", "Board", (600, 500)) == (window(), 1.0)
    assert "2 windows" in match_window([window(), window(id=2, x=50)], "Board", "Board", (600, 500))
    # Titles that cannot be read (empty): app and size alone, still exactly one.
    unread = [window(title=""), window(id=2, title="", width=640)]
    assert match_window(unread, "Board", "Board", (600, 500))[0]["id"] == 1
    assert "2 windows" in match_window([window(title=""), window(id=2, title="")], "Board", "Board", (600, 500))
    for others in ([window(width=640)], [window(app="Other")], [window(layer=3)], [window(on_screen=False)], []):
        assert "no on-screen window" in match_window(others, "Board", "Board", (600, 500)), others
    # A window larger than the driver's picture limit comes smaller: matched at that scale.
    found, scale = match_window([window(width=3000, height=2000)], "Board", "Board", (1500, 1000))
    assert found["id"] == 1 and scale == 0.5



def test_on_linux_the_window_is_found_by_its_read_title_and_size_on_the_whole_screen_never_by_app_name():
    """The driver names the app by its desktop entry, the helper by its X11 class: they differ (12-18, Linux)."""
    chrome = window(app="Chromium-browser", title="OSD click rerun")
    found = match_window([chrome, window(id=2, app="Xterm", title="Other")], "Google Chrome for Testing",
                         "OSD click rerun", (600, 500), by_app=False)
    assert found == (chrome, 1.0)
    twins = [chrome, window(id=2, app="Xterm", title="OSD click rerun")]
    assert "2 windows" in match_window(twins, "Google Chrome for Testing", "OSD click rerun", (600, 500), by_app=False)
    for others in ([window(app="Chromium-browser", title="")], [chrome | {"width": 640}]):
        assert "no on-screen window" in match_window(others, "X", "OSD click rerun", (600, 500), by_app=False)
    assert "no on-screen window" in match_window([window(title="")], "Board", "", (600, 500), by_app=False)


def test_a_chrome_window_the_driver_names_by_its_app_id_is_found_by_the_names_the_windows_helper_lists():
    """Measured on Windows Server 2025 with computer-use 8f79c0b: the driver names a Chrome window of its own profile
    by the window's AppUserModelID ("Chrome.<profile>.Default", an --app window "Chrome.<url>.<profile>.Default"), not
    "Google Chrome". The Windows helper lists that ID among the window's names, so the window is found by it."""
    driver_app = "Chrome.127.0.0.1_/host.html.osdlocalmoht.Default"
    chrome = window(app="Google Chrome", title="Blue square test", width=886, height=873) | {
        "names": ["Google Chrome", "chrome", driver_app]}
    other_profile = chrome | {"id": 2, "x": 900, "names": ["Google Chrome", "chrome", "Chrome.other.Default"]}
    assert match_window([chrome, other_profile], driver_app, "Blue square test", (886, 873)) == (chrome, 1.0)
    # Without the ID (main's helper), no window of that app is listed.
    plain = chrome | {"names": ["Google Chrome", "chrome"]}
    assert "none of its windows listed" in match_window([plain], driver_app, "Blue square test", (886, 873))


def test_the_windows_helper_lists_each_windows_app_id_and_its_start_name():
    """The helper adds the window's own AppUserModelID (PKEY_AppUserModel_ID) and Start's name for it to the names."""
    from pathlib import Path

    source = (Path(__file__).resolve().parents[1] / "native" / "screen-stream-win" / "ScreenStream.cs").read_text()
    listing = source[source.index("static object ListWindows()"):source.index("static object ListDisplays()")]
    assert "n = WithAppId(n, h, startNames);" in listing
    assert '"9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"' in source and "Id = 5" in source  # PKEY_AppUserModel_ID
    assert "SHGetPropertyStoreForWindow" in source and "1E87508D-89C2-42F0-8A7E-645A0F50CA58" in source  # AppsFolder


class Frames:
    def __init__(self, frames, fail=None):
        self.frames, self.fail, self.closed, self.change = list(frames), fail, False, None

    def wait_newer(self, seq, timeout=None):
        if self.fail:
            raise screen_stream.ScreenStreamError(self.fail)
        return self.frames.pop(0) if self.frames else None

    def window_change(self):
        return self.change

    def close(self):
        self.closed = True


def frame(size, seq=1, arrival=1_000_000_000, window=None):
    image = Image.new("RGB", size, (1, 2, 3))
    return SimpleNamespace(image=lambda: image, seq=seq, arrival_ns=arrival, window=window)


def test_a_frame_is_handed_out_at_the_window_pictures_size_with_its_time():
    source = WindowStream(Frames([frame((600, 500)), frame((601, 499), seq=2), frame((640, 500), seq=3)]),
                          (600, 500), now_ns=lambda: 1_250_000_000, monotonic=lambda: 100.0)
    shot = source.next(0, 0.1)
    # got 0.25 s before it was handed out, less one refresh for the delivery the helper cannot see
    assert shot.image.size == (600, 500) and shot.seq == 1 and abs(shot.got_at - (100.0 - 0.25 - DELIVERY)) < 1e-9
    assert abs(shot.age(now=101.0) - (1.25 + DELIVERY)) < 1e-9
    assert source.next(1, 0.1).image.size == (600, 500)  # a px of rounding is made good
    assert "not the window's 600x500" in source.next(2, 0.1)
    assert source.next(3, 0.1) is None  # a still screen


def test_a_frame_taken_while_the_window_was_elsewhere_is_not_handed_out():
    start = screen_stream.Window(10, 20, 600, 500, 0)
    frames = Frames([frame((600, 500), window=screen_stream.Window(30, 20, 600, 500, 0)),
                     frame((600, 500), seq=2, window=start)])
    frames.start_window = start
    source = WindowStream(frames, (600, 500))
    assert "a frame was taken after this: the window moved" in source.next(0, 0.1)
    assert source.next(1, 0.1).seq == 2


def test_a_frame_taken_while_another_window_was_over_it_is_not_handed_out():
    # Linux: the window's own pixels do not show a window over it; the helper marks such a frame covered.
    start = screen_stream.Window(10, 20, 600, 500, screen_stream.WINDOW_ON_SCREEN)
    covered = screen_stream.Window(10, 20, 600, 500, screen_stream.WINDOW_COVERED)
    frames = Frames([frame((600, 500), window=covered)])
    frames.start_window = start
    source = WindowStream(frames, (600, 500))
    assert "a frame was taken after this: another window is over it" in source.next(0, 0.1)


def test_a_stopped_stream_says_why():
    assert "the screen stream stopped: display gone" == WindowStream(Frames([], fail="display gone"), (1, 1)).next(0, 1)


class Module:
    ScreenStreamError = screen_stream.ScreenStreamError
    LINUX_RULES = screen_stream.LINUX_RULES

    def __init__(self, windows, offered=None, fail=None, moved=(0, 0), rules=screen_stream.LINUX_RULES):
        self.windows, self._offered, self.fail, self.started, self.moved = windows, offered, fail, [], moved
        self.rules = rules
        self.streams = []

    def offered(self):
        return self._offered

    def list_windows(self):
        return self.windows

    def ScreenStream(self, **options):  # noqa: N802 - stands in for the class
        module = self

        class Stream(Frames):
            def start(self):
                if isinstance(module.fail, BaseException):
                    raise module.fail
                if module.fail:
                    raise screen_stream.ScreenRecordingPermission(module.fail)
                module.started.append(options)
                self.rules = module.rules
                if options.get("window_id") is not None:  # where the helper found the window when it started
                    found = next(w for w in module.windows if w["id"] == options["window_id"])
                    self.start_window = screen_stream.Window(found["x"] + module.moved[0], found["y"] + module.moved[1],
                                                             found["width"], found["height"], 0)
                return self

        stream = Stream([])
        self.streams.append(stream)
        return stream


def test_the_stream_is_started_on_the_window_at_the_drivers_scale_with_its_area_watched_or_not_at_all(monkeypatch):
    own = "com.jirawatp.vayun"
    monkeypatch.setattr(area_stream.sys, "platform", "darwin")  # Linux takes the window by itself (``MODES``)
    module = Module([window()])
    caption = 'Window 0: "Board", App: Board'
    opened = open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module)
    assert isinstance(opened, area_stream.CoveredWindowStream) and area_stream.MODE == "window"
    # its own pixels; the area in screen points, for the windows over it
    assert module.started == [{"region": None, "window_id": 1, "scale": 1.0, "front_own": own,
                               "cover_area": (110, 70, 200, 200), "cover_own": own,
                               "cover_pass": ("Vayun ring", "Vayun ink")}]
    module = Module([window()])
    open_window_stream(caption, "Board", (600, 500), module=module, mode="region")
    assert module.started == [{"region": (10, 20, 600, 500), "window_id": 1, "scale": 1.0, "front_own": own,
                               "cover_area": (10.0, 20.0, 600.0, 500.0), "cover_own": own,
                               "cover_pass": ("Vayun ring", "Vayun ink")}]  # no area: the window
    assert open_window_stream(caption, "Board", (600, 500), module=Module([], offered="not macOS")) == "not macOS"
    assert "no on-screen window" in open_window_stream(caption, "Board", (600, 500), module=Module([]))
    assert "does not name its app" in open_window_stream("Window 0", "Board", (600, 500), module=Module([window()]))
    refused = open_window_stream(caption, "Board", (600, 500), module=Module([window()], fail="no Screen Recording"))
    assert refused.startswith("the screen stream could not start") and "Screen Recording" in refused


def test_macos_and_linux_get_a_stream_that_says_what_is_over_the_area_and_windows_does_not(monkeypatch):
    """darwin: always a CoveredWindowStream (``cover``), its helper asked to read the windows over the area. Linux:
    an X11WindowStream (``cover``, from the helper's newest read). Windows: a plain WindowStream with no ``cover``, so
    ``watch_area`` asks it nothing. The Windows helper gets no cover option; the Linux one gets the area alone (``cover_area``: its covered state counts a window over the area
    only), never a window of ours to let through by name."""
    caption = 'Window 0: "Board", App: Board'
    monkeypatch.setattr(area_stream, "x11_title", lambda window_id: None)  # no X server here
    for system in ("darwin", "linux", "win32"):
        monkeypatch.setattr(area_stream.sys, "platform", system)
        for area in ((100, 50, 300, 250), None):
            module = Module([window()])
            opened = open_window_stream(caption, "Board", (600, 500), area, module=module, system=system)
            assert isinstance(opened, WindowStream), (system, opened)
            options = module.started[-1]
            if system == "darwin":
                assert type(opened) is area_stream.CoveredWindowStream and callable(opened.cover)
                assert {"cover_area", "cover_own", "cover_pass"} <= set(options)
            elif system == "linux":
                assert type(opened) is area_stream.X11WindowStream and callable(opened.cover)
                covers = {key for key in options if key.startswith("cover")}
                assert covers == ({"cover_area"} if area else set()), options
            else:
                assert type(opened) is WindowStream and not hasattr(opened, "cover"), system
                covers = {key for key in options if key.startswith("cover")}
                assert covers == ({"cover_area"} if system == "linux" and area else set()), (system, options)


def test_the_area_is_watched_in_screen_points_at_the_drivers_scale():
    from openskydive_bridge.area_stream import cover_area

    assert cover_area(window(), 1.0, (100, 50, 300, 250)) == (110, 70, 200, 200)
    big = window(width=3000, height=2000)  # the driver's picture at half its points
    assert cover_area(big, 0.5, (100, 50, 300, 250)) == (210, 120, 400, 400)
    assert cover_area(big, 0.5, None) == (10.0, 20.0, 3000.0, 2000.0)


def test_with_a_stale_cover_read_the_system_is_asked_with_cover_wait(monkeypatch):
    from openskydive_bridge.area_stream import COVER_WAIT

    # Simulate macOS only in the stream selector. The clock still uses the host's time functions.
    monkeypatch.setattr(area_stream, "sys", SimpleNamespace(platform="darwin"))

    asked = []
    module = Module([window()])

    def read_cover(window_id, area, own, timeout, passes):
        asked.append((window_id, area, own, timeout, passes))
        return screen_stream.Cover(screen_stream.COVER_CLEAR, 0)

    module.read_cover = read_cover
    opened = open_window_stream('Window 0: "Board", App: Board', "Board", (600, 500), (100, 50, 300, 250),
                                module=module, system="darwin")
    assert opened.cover()[:2] == (True, None)  # the stand-in stream publishes nothing: the system is asked
    assert asked == [(1, (110, 70, 200, 200), "com.jirawatp.vayun", COVER_WAIT,
                      ("Vayun ring", "Vayun ink"))]


def test_what_is_over_the_area_comes_from_the_helper_only_while_its_read_is_current():
    """``cover``: the helper's read if at most COVER_GAP old, with its age; otherwise the system once more; with no
    answer from it, not known (the loop stops). Covered, or the area off the display, is said either way; a window
    not on screen is not known; nothing is ever taken for clear that was not read as clear."""
    import subprocess

    from openskydive_bridge.area_stream import COVER_GAP

    now = [2_000_000_000]
    fresh, stale = now[0] - 20_000_000, now[0] - int((COVER_GAP + 0.01) * 1e9)
    frames, asks = Frames([]), []
    cover = screen_stream.Cover

    def ask():
        asks.append(1)
        now[0] += 30_000_000  # the helper run once: 30 ms
        if isinstance(answer[0], BaseException):
            raise answer[0]
        return answer[0]

    answer = [cover(screen_stream.COVER_CLEAR, now[0])]
    source = area_stream.CoveredWindowStream(frames, (600, 500), now_ns=lambda: now[0], monotonic=lambda: 100.0,
                                             ask_cover=ask)
    frames.cover = lambda: frames.latest
    frames.latest = cover(screen_stream.COVER_CLEAR, fresh)
    assert source.cover() == (True, None, 0.02) and not asks
    frames.latest = cover(screen_stream.COVER_COVERED, fresh, 1, 7, 8)
    assert source.cover()[:2] == (True, "another window is over the area (window 7 of process 8)") and not asks
    frames.latest = cover(screen_stream.COVER_OFF_DISPLAY, fresh)
    assert source.cover()[:2] == (True, "the area is not all on one display")
    frames.latest = cover(screen_stream.COVER_NO_WINDOW, fresh)
    assert source.cover()[:2] == (False, "the window was not on screen, so what is over the area cannot be told")
    for latest in (cover(screen_stream.COVER_CLEAR, stale), None,
                   cover(screen_stream.COVER_CLEAR, now[0] + 5_000_000)):  # stale, none yet, from ahead
        frames.latest = latest
        asks.clear()
        known, why, age = source.cover()
        assert (known, why) == (True, None) and asks == [1] and abs(age - 0.03) < 1e-9, latest  # its own age
        stale, fresh = stale + 30_000_000, fresh + 30_000_000
    frames.latest = cover(screen_stream.COVER_CLEAR, stale)
    answer[0] = cover(screen_stream.COVER_COVERED, now[0], 2, 7, 8)
    assert source.cover()[0] is True and "window 7" in source.cover()[1]
    answer[0] = cover(screen_stream.COVER_NO_WINDOW, now[0])
    assert source.cover()[0] is False
    for error in (screen_stream.ScreenStreamError("x"), subprocess.TimeoutExpired("helper", 0.5), OSError("x")):
        answer[0] = error
        known, why, _ = source.cover()
        assert not known and type(error).__name__ in why  # not known: never "nothing over it"

    def torn():  # the helper's lock never settled: ScreenStream.cover gives up
        raise screen_stream.ScreenStreamError("could not read the helper's windows over the area")

    frames.cover = torn
    answer[0] = cover(screen_stream.COVER_COVERED, now[0], 1, 7, 8)
    asks.clear()
    assert source.cover()[:2] == (True, "another window is over the area (window 7 of process 8)") and asks == [1]
    assert not hasattr(WindowStream(Frames([]), (600, 500)), "cover")  # Linux, Windows: the loop asks nothing


def test_only_Vayuns_click_through_overlays_are_left_out_and_they_are_the_apps_own():
    """The titles left out are titles app.rs gives its windows (the ring's strips, the ink), so a renamed window
    fails here; the bar and the questions take clicks, the mascot does while the agent rests, and none is among them.
    That the ring and the ink are click-through is the app's (shown through show_click_through on every system) and
    was checked on the desktop (#125); this test does not read how app.rs builds them, so a change in that code alone
    does not fail it."""
    import re
    from pathlib import Path

    from openskydive_bridge.area_stream import OVERLAY_TITLES

    app = (Path(__file__).resolve().parents[2] / "src-tauri" / "src" / "app.rs").read_text()
    titles = set(re.findall(r'\.title\("([^"]+)"\)', app))
    assert set(OVERLAY_TITLES) <= set(titles), titles
    for title in ("Vayun", "Vayun mascot", "Vayun Settings", "Welcome to Vayun"):
        assert title in titles and title not in OVERLAY_TITLES


def test_a_still_frame_is_handed_out_again_only_on_the_streams_own_recent_confirmation_of_it():
    """``again``: only the helper's record of a complete or idle ScreenCaptureKit callback for this very frame, at most
    CONFIRM_GAP old, the window where it was; timed at that callback, less DELIVERY."""
    from openskydive_bridge.area_stream import CONFIRM_GAP

    now = [1_250_000_000]
    frames = Frames([frame((600, 500), seq=4)])
    frames.confirmed = lambda: frames.latest
    frames.latest = screen_stream.Confirmed(4, 1_230_000_000, 7)  # 20 ms before now
    source = WindowStream(frames, (600, 500), now_ns=lambda: now[0], monotonic=lambda: 100.0)
    assert source.again(4) is None  # nothing handed out yet
    shot = source.next(0, 0.1)
    again = source.again(4)
    assert again.image is shot.image and again.seq == 4 and abs(again.got_at - (100.0 - 0.02 - DELIVERY)) < 1e-9
    assert source.again(3) is None  # not the newest handed out
    frames.latest = screen_stream.Confirmed(5, 1_240_000_000, 7)  # a newer frame came: the screen changed
    assert source.again(4) is None
    frames.latest = screen_stream.Confirmed(4, now[0] - int((CONFIRM_GAP + 0.01) * 1e9), 7)  # callbacks stopped
    assert source.again(4) is None
    frames.latest = None  # no callback yet
    assert source.again(4) is None
    frames.latest = screen_stream.Confirmed(4, 1_240_000_000, 7)
    frames.change = "the window moved"
    assert source.again(4) is None
    frames.change = None
    assert source.again(4) is not None

    def broken():
        raise screen_stream.ScreenStreamError("closed")

    frames.confirmed = broken
    assert source.again(4) is None
    del frames.confirmed  # a stream that keeps no confirmations
    assert source.again(4) is None


def test_the_app_in_front_comes_from_the_helper_only_while_its_answer_is_current():
    """``front``: as foreground.MacForeground.front (the pid; None for Vayun's own bar or none), from the
    helper's read if at most FRONT_GAP old; otherwise not known, and the loop asks the system."""
    from openskydive_bridge.area_stream import FRONT_GAP

    now = 2_000_000_000
    frames = Frames([])
    source = WindowStream(frames, (600, 500), now_ns=lambda: now, monotonic=lambda: 100.0)
    assert source.front() == (False, None)  # a stream that does not publish it
    frames.front = lambda: frames.latest
    frames.latest = None
    assert source.front() == (False, None)  # no read yet
    frames.latest = screen_stream.FrontApp(77, now - 20_000_000, False)
    assert source.front() == (True, 77)
    frames.latest = screen_stream.FrontApp(77, now - 20_000_000, True)
    assert source.front() == (True, None)  # Vayun's own bar: None, as MacForeground gives
    frames.latest = screen_stream.FrontApp(0, now - 20_000_000, False)
    assert source.front() == (True, None)  # no app in front
    frames.latest = screen_stream.FrontApp(77, now - int((FRONT_GAP + 0.01) * 1e9), False)
    assert source.front() == (False, None)  # the helper stopped reading it

    def broken():
        raise screen_stream.ScreenStreamError("closed")

    frames.front = broken
    assert source.front() == (False, None)


class Titles:
    """An X11 display (``x11.Display``) with window properties."""

    def __init__(self, props):
        self.props, self.closed = props, False

    def text(self, window, name):
        return self.props.get((window, name))

    def close(self):
        self.closed = True


def test_the_streamed_windows_title_is_read_as_the_helper_lists_it_and_its_connection_closes_with_the_stream():
    from openskydive_bridge.area_stream import WindowStream, x11_title

    display = Titles({(7, "_NET_WM_NAME"): "OSD click rerun", (8, "WM_NAME"): "Old style"})
    assert x11_title(7, display)() == "OSD click rerun"
    assert x11_title(8, display)() == "Old style"
    assert x11_title(9, display)() is None

    class Inner:
        closed = False

        def close(self):
            self.closed = True

    inner, title = Inner(), x11_title(7, display)
    stream = WindowStream(inner, (600, 500), title=title)
    assert stream.title() == "OSD click rerun"
    stream.close()
    assert inner.closed and display.closed
    assert WindowStream(Inner(), (600, 500)).title is None  # macOS, Windows: no title reader


# -- Windows --------------------------------------------------------------------------------------


def test_a_window_is_matched_by_any_of_its_apps_names():
    """The Windows helper lists the program's description, product and file name: the driver's app name is one."""
    edge = window(app="Microsoft Edge", title="Inbox")
    edge["names"] = ["Microsoft Edge", "Microsoft Edge", "msedge"]
    assert match_window([edge], "msedge", "Inbox", (600, 500))[0] is edge
    assert match_window([edge], "MICROSOFT EDGE", "Inbox", (600, 500))[0] is edge
    assert "no on-screen window" in match_window([edge], "Edge", "Inbox", (600, 500))


def test_on_windows_the_display_at_the_windows_place_without_the_app_in_front_and_only_unscaled():
    caption = 'Window 0: "Board", App: Board'
    module = Module([window()])
    opened = open_window_stream(caption, "Board", (600, 500), module=module, mode="window", system="win32")
    assert isinstance(opened, WindowStream)
    # always the region (a window that comes over it shows), and no front_own: the loop asks the system
    assert module.started == [{"region": (10, 20, 600, 500), "window_id": 1}]
    assert not hasattr(opened, "cover")  # nothing of the macOS window-list read: the loop runs as before
    module = Module([window(width=601, height=499)])  # a pixel of rounding
    assert isinstance(open_window_stream(caption, "Board", (600, 500), module=module, system="win32"), WindowStream)
    module = Module([window(width=3000, height=2000)])  # the driver shrinks it: no stream, the driver every cycle
    why = open_window_stream(caption, "Board", (1500, 1000), module=module, system="win32")
    assert "screen's pixels only" in why and module.started == []


def test_a_frames_time_is_its_capture_when_the_helper_gives_it_and_that_is_earlier():
    def capture(at):
        shot = frame((600, 500), arrival=1_000_000_000)
        shot.capture_ns = at
        return shot

    frames = Frames([capture(900_000_000), capture(999_999_000), capture(0)])
    frames.info = {"capture_time": True}
    source = WindowStream(frames, (600, 500), now_ns=lambda: 1_250_000_000, monotonic=lambda: 100.0)
    assert abs(source.next(0, 0.1).got_at - (100.0 - 0.35)) < 1e-9  # captured 0.35 s ago: older than arrival says
    assert abs(source.next(0, 0.1).got_at - (100.0 - 0.25 - DELIVERY)) < 1e-9  # never later than arrival - DELIVERY
    assert abs(source.next(0, 0.1).got_at - (100.0 - 0.25 - DELIVERY)) < 1e-9  # none given
    frames = Frames([capture(900_000_000)])  # a macOS stream: its capture time is when the frame goes on glass
    source = WindowStream(frames, (600, 500), now_ns=lambda: 1_250_000_000, monotonic=lambda: 100.0)
    assert abs(source.next(0, 0.1).got_at - (100.0 - 0.25 - DELIVERY)) < 1e-9


def test_our_own_process_is_the_bridges_parent_or_the_one_named_and_only_if_it_is_the_app():
    from openskydive_bridge.area_stream import own_app_pid

    programs = {40: "/usr/bin/vayun", 41: "/usr/bin/python3", 42: "/opt/x/vayun (deleted)"}

    def program(pid):
        if pid not in programs:
            raise FileNotFoundError(pid)
        return programs[pid]

    assert own_app_pid({}, parent=lambda: 40, program=program) == 40  # the app started the bridge
    assert own_app_pid({}, parent=lambda: 41, program=program) is None  # a shell or an MCP client did
    assert own_app_pid({"VAYUN_APP_PID": "40"}, parent=lambda: 41, program=program) == 40  # beside the app
    assert own_app_pid({"VAYUN_APP_PID": "41"}, parent=lambda: 40, program=program) is None  # not the app
    assert own_app_pid({"VAYUN_APP_PID": "42"}, parent=lambda: 40, program=program) is None  # replaced since
    assert own_app_pid({"VAYUN_APP_PID": "43"}, parent=lambda: 40, program=program) is None  # gone
    assert own_app_pid({"VAYUN_APP_PID": "x"}, parent=lambda: 40, program=program) is None
    assert own_app_pid({}, parent=lambda: 1, program=program) is None  # orphaned


def test_on_linux_the_helper_is_told_the_area_where_windows_over_it_count_and_without_one_the_whole_window(
        monkeypatch):
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: None)
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    caption = 'Window 0: "Board", App: Board'
    module = Module([window()])
    open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module, system="linux")
    assert module.started[0]["cover_area"] == (110, 70, 200, 200)  # root pixels, as macOS's in screen points
    assert not {"cover_own", "cover_pass"} & set(module.started[0])  # no window of ours is let through by name
    module = Module([window()])
    open_window_stream(caption, "Board", (600, 500), module=module, system="linux")
    assert "cover_area" not in module.started[0]  # the helper then counts a window over any of the window


@pytest.mark.parametrize("moved", [(30, 0), (0, -1), (0.6, 0)])
def test_on_linux_a_window_that_moved_while_the_stream_started_gets_no_stream(monkeypatch, moved):
    # The area went to the helper in root pixels from the window list's place; the helper keeps it from where it found
    # the window. A move in between would have it watch beside the area, so the stream is not used.
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: None)
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    caption = 'Window 0: "Board", App: Board'
    module = Module([window()], moved=moved)
    why = open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module, system="linux")
    assert why == "the window moved while the screen stream started" and module.streams[0].closed
    module = Module([window()], moved=(0.4, 0))  # the helper's place in points, the list's in whole pixels
    assert isinstance(open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module,
                                         system="linux"), WindowStream)
    module = Module([window()], moved=(30, 0))  # with no area the whole window counts, wherever it is
    assert isinstance(open_window_stream(caption, "Board", (600, 500), module=module, system="linux"), WindowStream)


@pytest.mark.parametrize("own,expected", [(40, {"own_pid": 40}), (None, {})])
def test_on_linux_the_helper_is_told_our_own_process_and_elsewhere_never(monkeypatch, own, expected):
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: own)
    caption = 'Window 0: "Board", App: Board'
    module = Module([window()])
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    assert isinstance(open_window_stream(caption, "Board", (600, 500), module=module, system="linux"), WindowStream)
    assert {k: v for k, v in module.started[0].items() if k == "own_pid"} == expected
    module = Module([window()])
    monkeypatch.setattr(area_stream.sys, "platform", "darwin")
    open_window_stream(caption, "Board", (600, 500), module=module, system="darwin")
    assert "own_pid" not in module.started[0]


class Tracked:
    """The helper's tracked window: ``reads`` in turn ((state, read's age in s[, window over it, its kind]) or an
    exception), the last kept."""

    mode = "window"
    start_window = screen_stream.Window(10, 20, 600, 500, screen_stream.WINDOW_ON_SCREEN)

    def __init__(self, reads, clock):
        self.reads, self.clock, self.asked, self.place = list(reads), clock, 0, (10, 20, 600, 500)
        self.torn = 0  # reads whose stamp says another state than the locked read
        self.later = 0  # reads whose stamp is a newer write (same state, another time) than the locked read

    def window_read_by(self):
        self.asked += 1
        said = self.reads[min(self.asked, len(self.reads)) - 1]
        if isinstance(said, BaseException):
            raise said
        state, age, by, kind = (*said, 0, 0) if len(said) == 2 else said
        self.stamp = (state, int(self.clock[0] - age * 1e9))
        if self.torn:
            self.torn -= 1
            self.stamp = (screen_stream.WINDOW_ON_SCREEN if state != screen_stream.WINDOW_ON_SCREEN
                          else screen_stream.WINDOW_COVERED, self.stamp[1])
        at = self.stamp[1]
        if self.later:
            self.later -= 1
            self.stamp = (self.stamp[0], at + 1_000_000)  # 1 ms newer: the place read is from the write before
        return screen_stream.Window(*self.place, state), at, by, kind

    def window_stamp(self):
        return self.stamp


def _x11(reads):
    clock = [10_000_000_000]

    def nap(seconds):
        clock[0] += int(seconds * 1e9)

    tracked = Tracked(reads, clock)
    return area_stream.X11WindowStream(tracked, (600, 500), now_ns=lambda: clock[0], sleep=nap), tracked


def test_on_linux_the_cover_is_the_helpers_newest_read_of_the_window_and_only_when_it_is_fresh():
    from openskydive_bridge.area_stream import COVER_GAP, COVER_WAIT

    on, over = screen_stream.WINDOW_ON_SCREEN, screen_stream.WINDOW_COVERED
    source, _ = _x11([(on, 0.004)])
    known, why, age = source.cover()
    assert known and why is None and abs(age - 0.004) < 1e-6  # nothing over the area, and how old that is
    source, _ = _x11([(over, 0.004)])
    known, why, _ = source.cover()
    assert known and "another window is over the area" in why  # the click does not go
    source, tracked = _x11([(on, COVER_GAP + 0.03), (on, COVER_GAP + 0.03), (over, 0.001)])
    known, why, _ = source.cover()  # too old to say "nothing": a newer read is waited for, and it says covered
    assert known and "over the area" in why and tracked.asked == 3
    source, tracked = _x11([(on, COVER_GAP + 0.03)])
    known, why, _ = source.cover()  # no newer read within COVER_WAIT: it cannot be told
    assert not known and "s old" in why and tracked.asked > COVER_WAIT / 0.002 - 2
    for state, words in ((screen_stream.WINDOW_OFF_SCREEN, "not on screen"), (screen_stream.WINDOW_GONE, "closed")):
        known, why, _ = _x11([(state, 0.001)])[0].cover()
        assert not known and words in why and "cannot be told" in why
    known, why, _ = _x11([screen_stream.ScreenStreamError("torn")])[0].cover()
    assert not known and "could not be read" in why


def test_on_linux_the_cover_names_the_window_over_the_area_and_whether_it_is_input_only():
    over = screen_stream.WINDOW_COVERED
    cases = [((over, 0.0, 0x1a00003, screen_stream.WINDOW_BY_INPUT_ONLY), "window 0x1a00003, InputOnly"),
             ((over, 0.0, 0x2c00001, screen_stream.WINDOW_BY_INPUT_OUTPUT), "window 0x2c00001: a menu"),
             ((over, 0.0, 0, screen_stream.WINDOW_BY_UNREAD), "could not be read, so it counts as covered"),
             ((over, 0.0), "a menu, a tooltip or any window above it")]  # a helper that names none
    for read, words in cases:
        stream, _ = _x11([read])
        known, why, _age = stream.cover()
        assert known and words in why, why


def test_on_linux_an_older_helper_whose_cover_rules_are_not_this_bridges_gets_no_stream(monkeypatch):
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: None)
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    caption = 'Window 0: "Board", App: Board'
    for rules in (0, screen_stream.LINUX_RULES + 1):
        module = Module([window()], rules=rules)
        why = open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module, system="linux")
        assert isinstance(why, Refused) and "cover rules" in why and module.streams[0].closed, why
    module = Module([window()], rules=0)  # macOS has no such rules
    assert not isinstance(open_window_stream(caption, "Board", (600, 500), module=module, system="darwin"), str)


def test_on_linux_a_stream_that_is_not_of_one_window_says_nothing_about_the_area():
    stream, tracked = _x11([(screen_stream.WINDOW_ON_SCREEN, 0.0)])
    tracked.mode = "region"
    known, why, _ = stream.cover()
    assert not known and "not of one window" in why and tracked.asked == 0


def test_on_linux_the_cover_is_not_told_when_the_window_moved_or_changed_size_since_the_stream_started():
    for place in ((11, 20, 600, 500), (10, 20, 600, 501)):
        stream, tracked = _x11([(screen_stream.WINDOW_ON_SCREEN, 0.0)])
        tracked.place = place
        known, why, _ = stream.cover()
        assert not known and "not where it was agreed" in why, why
    stream, tracked = _x11([(screen_stream.WINDOW_ON_SCREEN, 0.0)])
    tracked.start_window = None
    assert stream.cover()[0] is False


def test_on_linux_a_locked_read_whose_state_is_not_the_stamps_is_read_again():
    stream, tracked = _x11([(screen_stream.WINDOW_COVERED, 0.0)])
    tracked.torn = 2  # the stamp says on screen twice: neither read is used
    known, why, _ = stream.cover()
    assert known and "over the area" in why and tracked.asked == 3


def test_on_linux_a_locked_read_from_another_write_than_the_stamp_is_read_again_even_with_the_same_state():
    stream, tracked = _x11([(screen_stream.WINDOW_ON_SCREEN, 0.01)])  # 10 ms old: fresh, and the newer stamp too
    tracked.later = 2  # the window may have moved between the two writes: its place is not taken from the older
    known, why, _ = stream.cover()
    assert known and why is None and tracked.asked == 3


def test_on_linux_a_helper_whose_shared_memory_is_another_layout_ends_the_area_mode(monkeypatch):
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: None)
    caption = 'Window 0: "Board", App: Board'
    for system, refused in (("linux", True), ("darwin", False)):
        module = Module([window()], fail=screen_stream.ScreenStreamLayout("not the layout this bridge reads"))
        why = open_window_stream(caption, "Board", (600, 500), (100, 50, 300, 250), module=module, system=system)
        assert isinstance(why, str) and "not the layout" in why and isinstance(why, Refused) is refused, why
