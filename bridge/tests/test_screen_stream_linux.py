"""The real Linux screen stream helper (bridge/native/screen-stream-linux) on an X server.

Skipped unless this is Linux under X11 with the helper built (scripts/build-screen-stream.sh); the window tests also
need ``xterm`` and ``xdotool`` and a window manager that sets ``_NET_ACTIVE_WINDOW``. Under Xvfb:
``Xvfb :99 & openbox & DISPLAY=:99 pytest tests/test_screen_stream_linux.py``.
"""

import os
import shutil
import subprocess
import sys
import time

import pytest

from openskydive_bridge import screen_stream as ss

pytestmark = pytest.mark.skipif(not sys.platform.startswith("linux") or ss.offered() is not None,
                                reason="Linux under X11 with the screen stream helper built")


def _until(predicate, limit=5.0):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        found = predicate()
        if found:
            return found
        time.sleep(0.02)
    return None


def _xdotool(*args):
    return subprocess.run(["xdotool", *args], check=True, capture_output=True, text=True, timeout=10).stdout


@pytest.fixture
def xterm():
    """A fresh xterm window, its id and pid; closed after."""
    if not (shutil.which("xterm") and shutil.which("xdotool")):
        pytest.skip("needs xterm and xdotool")
    title = f"osss-{time.monotonic_ns()}"
    proc = subprocess.Popen(["xterm", "-T", title, "-geometry", "60x15+40+60", "-e", "cat"])
    window = _until(lambda: next((w for w in ss.list_windows() if w["title"] == title and w["on_screen"]), None))
    assert window is not None, "the xterm window did not show"
    yield window, proc
    proc.kill()
    proc.wait()


def test_the_helper_lists_the_screen():
    (display,) = ss.list_displays()
    assert display["main"] and display["width"] > 0 and display["height"] > 0


def test_synthetic_frames_come_and_confirm_themselves():
    with ss.ScreenStream(synthetic=(16, 8), fps=120) as stream:
        first = stream.wait_newer(0, timeout=2)
        assert first is not None and first.width == 16 and first.pixels[0] == first.seq & 0xFF
        later = stream.wait_newer(first.seq, timeout=2)
        assert later.seq > first.seq
        assert _until(lambda: (stream.confirmed() or ss.Confirmed(0, 0, 0)).seq >= later.seq)


def test_a_region_or_a_scale_is_refused():
    with pytest.raises(ss.ScreenStreamError, match="not offered on Linux"):
        ss.ScreenStream(region=(0, 0, 10, 10)).start()


def test_the_window_by_itself_its_place_and_changes(xterm):
    window, _ = xterm
    assert window["app"] == "XTerm"
    with ss.ScreenStream(window_id=window["id"], front_own="com.jirawatp.vayun") as stream:
        assert stream.mode == "window" and (stream.width, stream.height) == (window["width"], window["height"])
        assert stream.start_window.origin == (window["x"], window["y"])
        first = stream.wait_newer(0, timeout=2)
        assert first is not None and first.age_ms() < 500
        image = first.image()
        assert image.size == (window["width"], window["height"]) and len(set(image.getdata())) > 1  # text drawn

        # A still window: no new frame, and the newest is confirmed again and again, within ~10 ms.
        _until(lambda: stream.wait_newer(stream.latest_seq, timeout=0.3) is None)
        seq = stream.latest_seq
        a = _until(lambda: (lambda c: c if c and c.seq == seq else None)(stream.confirmed()))
        time.sleep(0.1)
        b = stream.confirmed()
        assert b.seq == seq and b.ns > a.ns and b.idle_count > a.idle_count and b.age_ms() < 60

        # Typing changes the window: a new frame comes, and nothing confirms the old one after it.
        _xdotool("windowactivate", "--sync", str(window["id"]))
        _xdotool("type", "--window", str(window["id"]), "hello")
        newer = stream.wait_newer(seq, timeout=2)
        assert newer is not None and newer.seq > seq
        assert _until(lambda: stream.confirmed().seq == stream.latest_seq)

        # Moving it: the frames and the header say so.
        assert stream.window_change() is None
        _xdotool("windowmove", "--sync", str(window["id"]), "100", "120")  # clear of openbox's centred popups
        reason = _until(lambda: stream.window_change()) or ""
        assert reason.startswith("the window moved"), reason


def test_the_app_in_front_is_published_and_follows_a_switch(xterm):
    window, proc = xterm
    with ss.ScreenStream(window_id=window["id"], front_own="com.jirawatp.vayun") as stream:
        _xdotool("windowactivate", "--sync", str(window["id"]))
        front = _until(lambda: (lambda f: f if f and f.pid == proc.pid else None)(stream.front()))
        assert front is not None and not front.own and (ss.now_ns() - front.ns) / 1e6 < 50


@pytest.mark.parametrize("how,reason", [
    (("windowunmap", "--sync"), "not on screen"),
    (("windowkill",), "closed"),
])
def test_a_window_that_goes_stops_the_frames_and_says_why(xterm, how, reason):
    window, _ = xterm
    with ss.ScreenStream(window_id=window["id"]) as stream:
        stream.wait_newer(0, timeout=2)
        _xdotool(*how, str(window["id"]))
        assert reason in (_until(lambda: stream.window_change()) or "")
        seq = stream.latest_seq
        time.sleep(0.1)
        assert stream.latest_seq == seq  # no frame after it
        confirmed = stream.confirmed()
        assert confirmed.seq == 0 or confirmed.age_ms() > 80  # nothing vouches for the old frame any more


# -- covered: a window over the target, which its own pixels do not show ---------------------------------------------

POPUP = r"""
import ctypes, sys, time
X = ctypes.CDLL("libX11.so.6")
X.XOpenDisplay.restype = ctypes.c_void_p
X.XDefaultRootWindow.restype = ctypes.c_ulong
X.XDefaultRootWindow.argtypes = [ctypes.c_void_p]  # else the display's 64-bit pointer is cut to an int
X.XCreateSimpleWindow.restype = ctypes.c_ulong
X.XCreateSimpleWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.c_int] * 2 + [ctypes.c_uint] * 3 + [
    ctypes.c_ulong] * 2


class Attributes(ctypes.Structure):  # XSetWindowAttributes
    _fields_ = [("background_pixmap", ctypes.c_ulong), ("background_pixel", ctypes.c_ulong),
                ("border_pixmap", ctypes.c_ulong), ("border_pixel", ctypes.c_ulong), ("bit_gravity", ctypes.c_int),
                ("win_gravity", ctypes.c_int), ("backing_store", ctypes.c_int), ("backing_planes", ctypes.c_ulong),
                ("backing_pixel", ctypes.c_ulong), ("save_under", ctypes.c_int), ("event_mask", ctypes.c_long),
                ("do_not_propagate_mask", ctypes.c_long), ("override_redirect", ctypes.c_int),
                ("colormap", ctypes.c_ulong), ("cursor", ctypes.c_ulong)]


X.XChangeWindowAttributes.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.POINTER(Attributes)]
X.XMapRaised.argtypes = X.XUnmapWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
X.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x, y = int(sys.argv[1]), int(sys.argv[2])
dpy = X.XOpenDisplay(None)
parent = int(sys.argv[3], 0) if len(sys.argv) > 3 else X.XDefaultRootWindow(dpy)
w = X.XCreateSimpleWindow(dpy, parent, x, y, 60, 40, 0, 0, 0xFFFFFF)
# Override-redirect, as a menu or tooltip is; inside a frame too, so the window manager leaves it where it is.
X.XChangeWindowAttributes(dpy, w, 1 << 9, ctypes.byref(Attributes(override_redirect=1)))  # CWOverrideRedirect
X.XMapRaised(dpy, w)
X.XSync(dpy, 0)
print("mapped", flush=True)
sys.stdin.readline()  # until the test says
X.XUnmapWindow(dpy, w)
X.XSync(dpy, 0)
print("unmapped", flush=True)
sys.stdin.readline()
"""


def _popup(x, y, parent=None):
    """An override-redirect window (as a menu or tooltip is) of 60x40 at x, y: say(), then say() to unmap it.

    With ``parent``, a child of that window instead, at x, y inside it."""
    extra = [hex(parent)] if parent else []
    proc = subprocess.Popen([sys.executable, "-c", POPUP, str(x), str(y), *extra], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True)
    assert proc.stdout.readline().strip() == "mapped"

    def say():
        proc.stdin.write("\n")
        proc.stdin.flush()
        return proc.stdout.readline().strip()
    return proc, say


def _still_confirmed(stream):
    """The newest frame is confirmed, recently: what ``area_stream.WindowStream.again`` needs."""
    latest = stream.confirmed()
    return latest is not None and latest.seq == stream.latest_seq and latest.age_ms() < 60


def test_a_window_put_over_it_is_seen_and_stops_the_stream(xterm):
    from openskydive_bridge.area_stream import WindowStream

    window, _ = xterm
    other = subprocess.Popen(["xterm", "-T", f"over-{time.monotonic_ns()}", "-geometry", "20x5+900+600", "-e", "cat"])
    try:
        other_window = _until(lambda: next((w for w in ss.list_windows() if w["title"].startswith("over-")
                                            and w["on_screen"]), None))
        with ss.ScreenStream(window_id=window["id"]) as stream:
            source = WindowStream(stream, (window["width"], window["height"]))
            assert not isinstance(source.next(0, 2), str) and stream.window_change() is None
            assert _until(lambda: _still_confirmed(stream))  # another window above, elsewhere: not covered
            # Put it over a corner of the target.
            _xdotool("windowmove", "--sync", str(other_window["id"]), str(int(window["x"] + window["width"] - 30)),
                     str(int(window["y"] + window["height"] - 20)))
            _xdotool("windowraise", str(other_window["id"]))
            reason = _until(lambda: stream.window_change())
            assert reason and "another window is over it" in reason
            assert not _still_confirmed(stream)  # nothing vouches for the picture while it is covered
            assert source.again(stream.latest_seq) is None
            # Away again: not covered any more, and a fresh frame is taken and confirmed.
            _xdotool("windowmove", "--sync", str(other_window["id"]), "900", "600")
            assert _until(lambda: stream.window_change() is None)
            assert _until(lambda: _still_confirmed(stream))
    finally:
        other.kill()
        other.wait()


def test_a_menu_or_tooltip_over_it_is_seen(xterm):
    window, _ = xterm
    with ss.ScreenStream(window_id=window["id"]) as stream:
        stream.wait_newer(0, timeout=2)
        assert _until(lambda: _still_confirmed(stream))
        popup, say = _popup(int(window["x"]) + 10, int(window["y"]) + 10)  # override-redirect, over it
        try:
            assert "another window is over it" in (_until(lambda: stream.window_change()) or "")
            assert not _still_confirmed(stream)
            assert say() == "unmapped"
            assert _until(lambda: stream.window_change() is None)
            assert _until(lambda: _still_confirmed(stream))
        finally:
            popup.kill()
            popup.wait()
        far, say = _popup(5, 5)  # elsewhere on screen: not over it
        try:
            time.sleep(0.1)
            assert stream.window_change() is None and _until(lambda: _still_confirmed(stream))
        finally:
            far.kill()
            far.wait()


def test_a_covered_window_is_not_streamed_at_all(xterm):
    window, _ = xterm
    popup, _ = _popup(int(window["x"]) + 10, int(window["y"]) + 10)
    try:
        with pytest.raises(ss.ScreenStreamError, match="covered"):
            ss.ScreenStream(window_id=window["id"]).start()
    finally:
        popup.kill()
        popup.wait()


def _parent(window_id):
    out = subprocess.run(["xwininfo", "-children", "-id", str(window_id)], check=True, capture_output=True,
                         text=True, timeout=10).stdout
    return int(next(line for line in out.splitlines() if "Parent window id:" in line).split()[3], 16)


def test_a_window_over_it_inside_its_frame_is_seen(xterm):
    """Covered below the root's own children: a sibling above it inside the window manager's frame."""
    if not shutil.which("xwininfo"):
        pytest.skip("needs xwininfo")
    window, _ = xterm
    frame = _parent(window["id"])
    with ss.ScreenStream(window_id=window["id"]) as stream:
        stream.wait_newer(0, timeout=2)
        assert _until(lambda: _still_confirmed(stream))
        # Over the target's corner, in the frame's own coordinates; above it, since it is mapped last.
        inside, say = _popup(0, 0, parent=frame)
        try:
            assert "another window is over it" in (_until(lambda: stream.window_change()) or "")
            assert not _still_confirmed(stream)
            assert say() == "unmapped"
            assert _until(lambda: stream.window_change() is None)
            assert _until(lambda: _still_confirmed(stream))
        finally:
            inside.kill()
            inside.wait()


# -- Vayun's own click-through strips (the edge ring) with --own-pid ----------------------------------------------

STRIP = r"""
import ctypes, sys
X = ctypes.CDLL("libX11.so.6")
Xext = ctypes.CDLL("libXext.so.6")
X.XOpenDisplay.restype = ctypes.c_void_p
X.XDefaultRootWindow.restype = ctypes.c_ulong
X.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
X.XCreateSimpleWindow.restype = ctypes.c_ulong
X.XCreateSimpleWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.c_int] * 2 + [ctypes.c_uint] * 3 + [
    ctypes.c_ulong] * 2


class Attributes(ctypes.Structure):  # XSetWindowAttributes
    _fields_ = [("background_pixmap", ctypes.c_ulong), ("background_pixel", ctypes.c_ulong),
                ("border_pixmap", ctypes.c_ulong), ("border_pixel", ctypes.c_ulong), ("bit_gravity", ctypes.c_int),
                ("win_gravity", ctypes.c_int), ("backing_store", ctypes.c_int), ("backing_planes", ctypes.c_ulong),
                ("backing_pixel", ctypes.c_ulong), ("save_under", ctypes.c_int), ("event_mask", ctypes.c_long),
                ("do_not_propagate_mask", ctypes.c_long), ("override_redirect", ctypes.c_int),
                ("colormap", ctypes.c_ulong), ("cursor", ctypes.c_ulong)]


class SizeHints(ctypes.Structure):  # XSizeHints
    _fields_ = [("flags", ctypes.c_long), ("x", ctypes.c_int), ("y", ctypes.c_int), ("width", ctypes.c_int),
                ("height", ctypes.c_int)] + [(n, ctypes.c_int) for n in (
                    "min_width", "min_height", "max_width", "max_height", "width_inc", "height_inc",
                    "min_aspect_x", "min_aspect_y", "max_aspect_x", "max_aspect_y", "base_width", "base_height",
                    "win_gravity")]


X.XChangeWindowAttributes.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.POINTER(Attributes)]
X.XSetWMNormalHints.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.POINTER(SizeHints)]
X.XStoreName.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_char_p]
X.XMapRaised.argtypes = X.XUnmapWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
X.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
Xext.XShapeCombineRectangles.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                         ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
x, y, w, h = (int(v) for v in sys.argv[1:5])
flags = set(sys.argv[5:])
dpy = X.XOpenDisplay(None)
win = X.XCreateSimpleWindow(dpy, X.XDefaultRootWindow(dpy), x, y, w, h, 0, 0, 0x50AAFF)
X.XStoreName(dpy, win, b"osss-target" if "target" in flags else b"Vayun ring")
if "framed" in flags:  # managed by the window manager, which puts it in a frame of its own, where it asks
    X.XSetWMNormalHints(dpy, win, ctypes.byref(SizeHints(flags=1 | 2, x=x, y=y, width=w, height=h)))  # USPosition|USSize
    if "target" not in flags:  # no title bar, as GTK asks for an undecorated window (the ring's strips)
        X.XInternAtom.restype = ctypes.c_ulong
        X.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
        X.XChangeProperty.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_int,
                                      ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
        motif = X.XInternAtom(dpy, b"_MOTIF_WM_HINTS", 0)
        hints = (ctypes.c_long * 5)(2, 0, 0, 0, 0)  # flags: decorations; decorations: none
        X.XChangeProperty(dpy, win, motif, motif, 32, 0, hints, 5)  # PropModeReplace
else:  # override-redirect: where it is, with no frame
    X.XChangeWindowAttributes(dpy, win, 1 << 9, ctypes.byref(Attributes(override_redirect=1)))
if "click-through" in flags:  # an empty input shape: the X server sends it no pointer event
    Xext.XShapeCombineRectangles(dpy, win, 2, 0, 0, None, 0, 0, 0)  # ShapeInput, ShapeSet, Unsorted
X.XMapRaised(dpy, win)
X.XSync(dpy, 0)
if "click-through" in flags and "framed" in flags:
    # Openbox gives its frame the window's input shape only when that changes after it took the window (as the
    # app does on the resize that follows: src-tauri/src/app.rs, keep_click_through).
    import time
    time.sleep(0.2)
    Xext.XShapeCombineRectangles(dpy, win, 2, 0, 0, None, 0, 0, 0)
    X.XSync(dpy, 0)
print("mapped", win, flush=True)
sys.stdin.readline()
"""


def _strip(x, y, w, h, *flags):
    """A window titled as the edge ring's strips are, of this process's own client: (process, its window id)."""
    proc = subprocess.Popen([sys.executable, "-c", STRIP, str(x), str(y), str(w), str(h), *flags],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    line = proc.stdout.readline().split()
    assert line[:1] == ["mapped"], line
    return proc, int(line[1])


@pytest.fixture(params=["bare", "framed"])
def target(request):
    """A plain window of another client to stream, at about 100,100, 300x200: override-redirect (no frame), or one
    the window manager frames. Each strip is made the same way, so it is stacked above it."""
    flags = ("target", "framed") if request.param == "framed" else ("target",)
    proc, window_id = _strip(100, 100, 300, 200, *flags)
    time.sleep(0.3)  # framed and mapped by the window manager
    yield {"id": window_id, "x": 100, "y": 100, "flags": flags[1:]}
    proc.kill()
    proc.wait()


def _over(window, *flags, width=200, height=6, own=True, other_pid=None, without=None, inside=False):
    """Whether the stream counts a strip over the top of ``window`` as covering it: True when it will not start.
    The strip is made as the window is (framed or not); ``without``: the helper acts as if the X server lacked it."""
    flags = (*flags, *window.get("flags", ()))
    # 40 px down: below a framed target's title bar, on its own pixels
    proc, strip_id = _strip(int(window["x"]) + 10, int(window["y"]) + 40, width, height, *flags)
    guest = _popup(0, 0, parent=strip_id)[0] if inside else None  # another client's window inside the strip
    try:
        time.sleep(0.3)  # the window manager frames a managed one
        own_pid = other_pid or (proc.pid if own else None)
        try:
            extra = ["--without", without] if without else None
            ss.ScreenStream(window_id=window["id"], own_pid=own_pid, extra_args=extra).start().close()
        except ss.ScreenStreamError as error:
            assert "covered" in str(error), error
            return True
        return False
    finally:
        for p in (guest, proc):
            if p is not None:
                p.kill()
                p.wait()


def test_our_own_thin_click_through_strip_over_it_is_not_counted(target):
    window = target
    assert not _over(window, "click-through")


def test_without_our_pid_every_strip_counts(target):
    window = target
    assert _over(window, "click-through", own=False)


def test_a_strip_that_takes_clicks_counts_though_it_is_ours_and_named_as_the_ring(target):
    window = target
    assert _over(window)


def test_a_click_through_strip_of_another_process_counts(target):
    window = target
    assert _over(window, "click-through", other_pid=os.getpid())


def test_our_strip_with_another_clients_window_inside_it_counts(target):
    assert _over(target, "click-through", inside=True)


def test_a_click_through_window_of_ours_that_is_not_thin_counts(target):
    window = target
    assert _over(window, "click-through", width=60, height=40)


@pytest.mark.parametrize("missing,counts", [(None, False), ("X-Resource", True)])
def test_a_strip_whose_input_shape_or_owner_cannot_be_read_counts(missing, counts, monkeypatch):
    """On an X server without X-Resource our own thin click-through strip counts as over it (with it there, on the
    same kind of server, it does not). Xvfb cannot turn SHAPE off: see the next test."""
    xvfb = shutil.which("Xvfb")
    if not xvfb:
        pytest.skip("needs Xvfb")
    read, write = os.pipe()
    without = ["-extension", missing] if missing else []
    server = subprocess.Popen([xvfb, "-displayfd", str(write), "-screen", "0", "800x600x24", "-nolisten", "tcp",
                               *without], pass_fds=(write,), stderr=subprocess.DEVNULL)
    os.close(write)
    try:
        number = os.read(read, 16).decode().strip()
        assert number, "Xvfb did not start"
        monkeypatch.setenv("DISPLAY", f":{number}")
        proc, target_id = _strip(100, 100, 300, 200, "target")  # a plain window to stream, on that server
        try:
            assert _over({"id": target_id, "x": 100, "y": 100}, "click-through") is counts
        finally:
            proc.kill()
            proc.wait()
    finally:
        os.close(read)
        server.kill()
        server.wait()


@pytest.mark.parametrize("without", ["SHAPE", "X-Resource"])
def test_a_strip_counts_when_the_helper_cannot_read_its_input_shape_or_owner(target, without):
    assert _over(target, "click-through", without=without)


# -- --cover-area: only a window over the area the loop clicks in counts (as on macOS) --------------------------------

def _covered_with_area(target, area, at):
    """Whether the stream of ``target`` will not start with a 60x40 override-redirect window at ``at`` (root px),
    given ``area`` (root px; None: no --cover-area). Every window counts the same: ours, another app's, any."""
    popup, _ = _popup(*at)
    try:
        time.sleep(0.2)
        try:
            ss.ScreenStream(window_id=target["id"], cover_area=area).start().close()
        except ss.ScreenStreamError as error:
            assert "covered" in str(error), error
            return True
        return False
    finally:
        popup.kill()
        popup.wait()


# The target is about 100,100, 300x200 (framed: its client area a little lower); the area 150,180, 100x60 inside it.
AREA = (150.0, 180.0, 100.0, 60.0)


def test_a_window_over_the_target_but_outside_the_area_does_not_count(target):
    assert not _covered_with_area(target, AREA, (320, 110))  # over the target's top right, away from the area
    assert _covered_with_area(target, None, (320, 110))  # without an area it does: over the window


def test_a_window_over_the_area_counts_whoever_it_is_ours_included(target):
    assert _covered_with_area(target, AREA, (170, 190))  # wholly inside the area


def test_a_window_over_only_the_areas_edge_counts(target):
    assert _covered_with_area(target, AREA, (95 + 150, 230))  # 5 px into the area's right edge, 10 px into its foot
    # The area ends at x 249.2: rounded outwards, a window from x 249 is over it (cut down to whole pixels, it is not).
    assert _covered_with_area(target, (150.0, 180.0, 99.2, 60.0), (249, 200))


def test_a_window_beside_the_area_touching_its_edge_does_not_count(target):
    assert not _covered_with_area(target, AREA, (250, 190))  # x 250..310: begins where the area ends (150 + 100)
    assert not _covered_with_area(target, AREA, (170, 140))  # y 140..180: ends where the area begins


def test_a_window_that_comes_over_the_area_while_it_streams_is_seen(target):
    with ss.ScreenStream(window_id=target["id"], cover_area=AREA) as stream:
        assert stream.window_change() is None
        beside, _ = _popup(320, 110)  # over the target, outside the area: still streamed
        try:
            time.sleep(0.3)
            assert stream.window_change() is None
        finally:
            beside.kill()
            beside.wait()
        popup, hide = _popup(170, 190)
        try:
            reason = _until(lambda: stream.window_change())
            assert reason and "another window is over it" in reason
            assert hide() == "unmapped"
            assert _until(lambda: stream.window_change() is None)  # gone again: not covered any more
        finally:
            popup.kill()
            popup.wait()


def _ours_over_area(target, x, y, w, h, *flags):
    """Whether the stream of ``target``, given AREA and our pid, counts a window of ours (a strip as the ring's, made
    as the target is) at x, y, w x h over the area as covering it."""
    proc, _ = _strip(x, y, w, h, *flags, *target.get("flags", ()))
    try:
        time.sleep(0.3)
        try:
            ss.ScreenStream(window_id=target["id"], cover_area=AREA, own_pid=proc.pid).start().close()
        except ss.ScreenStreamError as error:
            assert "covered" in str(error), error
            return True
        return False
    finally:
        proc.kill()
        proc.wait()


def test_with_an_area_our_thin_click_through_strip_over_it_is_let_through_and_nothing_else_of_ours(target):
    assert not _ours_over_area(target, 160, 200, 80, 6, "click-through")  # #129's rule, the same over the area
    assert _ours_over_area(target, 160, 190, 60, 40, "click-through")  # ours, click-through, not thin: counts
    assert _ours_over_area(target, 160, 200, 80, 6)  # ours, thin, takes clicks: counts


@pytest.mark.parametrize("area", [(150.0, 180.0, 0.0, 60.0), (150.0, 180.0, -5.0, 60.0), (float("nan"), 180.0, 100.0,
                                  60.0), (float("inf"), 180.0, 100.0, 60.0), (50.0, 180.0, 100.0, 60.0),
                                  (150.0, 180.0, 400.0, 60.0)])
def test_an_area_that_is_missing_unusable_or_not_inside_the_window_leaves_the_whole_window_counting(target, area):
    assert _covered_with_area(target, area, (320, 110))


def test_an_area_the_helper_cannot_read_leaves_the_whole_window_counting(target):
    popup, _ = _popup(320, 110)
    try:
        time.sleep(0.2)
        with pytest.raises(ss.ScreenStreamError, match="covered"):
            ss.ScreenStream(window_id=target["id"], extra_args=["--cover-area", "150,180,wide,60"]).start().close()
    finally:
        popup.kill()
        popup.wait()


def test_the_cover_before_a_click_is_the_helpers_fresh_read_and_sees_a_window_come_over_the_area(target):
    from openskydive_bridge.area_stream import COVER_GAP, X11WindowStream

    with ss.ScreenStream(window_id=target["id"], cover_area=AREA) as stream:
        source = X11WindowStream(stream, (300, 200))
        for _ in range(20):  # still: the helper's reads (confirmations, every 50 ms at most) keep it fresh
            known, why, age = source.cover()
            assert known and why is None and 0 <= age <= COVER_GAP
            time.sleep(0.01)
        popup, hide = _popup(170, 190)  # over the area; mapped (and synced) when this returns
        try:
            mapped = time.monotonic()
            assert _until(lambda: source.cover()[1] is not None, limit=1.0)
            print(f"covered seen {1000 * (time.monotonic() - mapped):.1f} ms after the window was mapped")
            known, why, _ = source.cover()
            assert known and "over the area" in why
            assert hide() == "unmapped"
            assert _until(lambda: source.cover()[1] is None)  # gone again: nothing over the area
        finally:
            popup.kill()
            popup.wait()


def test_the_helper_says_its_cover_rules_and_stamps_the_state_with_its_time_in_one_word(target):
    with ss.ScreenStream(window_id=target["id"], cover_area=AREA) as stream:
        assert stream.rules == ss.LINUX_RULES
        for _ in range(50):
            stamp = stream.window_stamp()
            window, at = stream.window_read()
            if stamp == (window.state, at):  # else the helper wrote in between: read again
                break
        else:
            raise AssertionError(f"the stamp {stamp} never matched the window read {window}, {at}")
        assert stamp[0] == ss.WINDOW_ON_SCREEN and stamp[1] > 0


def test_a_window_moved_after_the_stream_started_has_no_cover_answer_until_it_is_back(target):
    from openskydive_bridge.area_stream import X11WindowStream

    if not shutil.which("xdotool"):
        pytest.skip("needs xdotool")
    with ss.ScreenStream(window_id=target["id"], cover_area=AREA) as stream:
        source = X11WindowStream(stream, (300, 200))
        assert source.cover()[:2] == (True, None)
        moved = subprocess.run(["xdotool", "windowmove", str(target["id"]), "140", "100"], capture_output=True)
        if moved.returncode != 0:
            pytest.skip("xdotool could not move the window")
        assert _until(lambda: not source.cover()[0], limit=1.0)
        assert "not where it was agreed" in source.cover()[1]


# -- InputOnly windows: they draw nothing but take the clicks sent where they lie -------------------------------------

INPUT_ONLY = r"""
import ctypes, sys
X = ctypes.CDLL("libX11.so.6")
X.XOpenDisplay.restype = ctypes.c_void_p
X.XDefaultRootWindow.restype = ctypes.c_ulong
X.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
X.XCreateWindow.restype = X.XCreateSimpleWindow.restype = ctypes.c_ulong
X.XCreateSimpleWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.c_int] * 2 + [ctypes.c_uint] * 3 + [
    ctypes.c_ulong] * 2


class Attributes(ctypes.Structure):  # XSetWindowAttributes
    _fields_ = [("background_pixmap", ctypes.c_ulong), ("background_pixel", ctypes.c_ulong),
                ("border_pixmap", ctypes.c_ulong), ("border_pixel", ctypes.c_ulong), ("bit_gravity", ctypes.c_int),
                ("win_gravity", ctypes.c_int), ("backing_store", ctypes.c_int), ("backing_planes", ctypes.c_ulong),
                ("backing_pixel", ctypes.c_ulong), ("save_under", ctypes.c_int), ("event_mask", ctypes.c_long),
                ("do_not_propagate_mask", ctypes.c_long), ("override_redirect", ctypes.c_int),
                ("colormap", ctypes.c_ulong), ("cursor", ctypes.c_ulong)]


X.XCreateWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int, ctypes.c_uint, ctypes.c_uint,
                            ctypes.c_uint, ctypes.c_int, ctypes.c_uint, ctypes.c_void_p, ctypes.c_ulong,
                            ctypes.POINTER(Attributes)]
X.XChangeWindowAttributes.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.POINTER(Attributes)]
X.XInternAtom.restype = ctypes.c_ulong
X.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
X.XChangeProperty.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_int,
                              ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
X.XMapRaised.argtypes = X.XMapWindow.argtypes = X.XAddToSaveSet.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
X.XReparentWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_int, ctypes.c_int]
X.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
x, y, w, h = (int(v) for v in sys.argv[1:5])
flags = set(sys.argv[5:])
opts = dict(f.split("=") for f in flags if "=" in f)
dpy = X.XOpenDisplay(None)
root = X.XDefaultRootWindow(dpy)
over = Attributes(override_redirect=1)  # where it is, with no frame
if "frame" in opts:  # as a window manager does: the target (100,100 300x200) into a frame of this client's own
    target = int(opts["frame"])
    frame = X.XCreateSimpleWindow(dpy, root, 100, 100, 300, 200, 0, 0, 0)
    X.XChangeWindowAttributes(dpy, frame, 1 << 9, ctypes.byref(over))
    X.XAddToSaveSet(dpy, target)  # back to root when this client goes
    inner = frame
    for _ in range(int(opts.get("depth", 1)) - 1):  # windows of its own between the frame and the target
        inner = X.XCreateSimpleWindow(dpy, inner, 0, 0, 300, 200, 0, 0, 0)
        X.XMapWindow(dpy, inner)
    X.XReparentWindow(dpy, target, inner, 0, 0)
    X.XMapWindow(dpy, frame)
if "wm" in flags:  # this client claims to be the window manager, as one does: root's _NET_SUPPORTING_WM_CHECK
    check = X.XCreateSimpleWindow(dpy, root, -10, -10, 1, 1, 0, 0, 0)
    prop, kind = X.XInternAtom(dpy, b"_NET_SUPPORTING_WM_CHECK", 0), X.XInternAtom(dpy, b"WINDOW", 0)
    for on in (root, check):
        X.XChangeProperty(dpy, on, prop, kind, 32, 0, ctypes.byref(ctypes.c_ulong(check)), 1)
parent = int(opts["in"]) if "in" in opts else root  # "in": inside another client's window
if "focus" in flags:  # as GTK's focus window: 1x1 InputOnly at -1,-1 inside a top level of its own (60x40 at x, y)
    parent = X.XCreateSimpleWindow(dpy, root, x, y, 60, 40, 0, 0, 0xFFFFFF)
    X.XChangeWindowAttributes(dpy, parent, 1 << 9, ctypes.byref(over))
    x, y, w, h = -1, -1, 1, 1
win = X.XCreateWindow(dpy, parent, x, y, w, h, 0, 0, 2, None, 1 << 9, ctypes.byref(over))  # InputOnly
for _ in range(int(opts.get("kids", 0))):  # InputOnly windows of its own inside it
    X.XCreateWindow(dpy, win, 0, 0, 1, 1, 0, 0, 2, None, 0, None)
X.XMapRaised(dpy, win)
if parent != root:
    X.XMapRaised(dpy, parent)
X.XSync(dpy, 0)
print("mapped", win, flush=True)
sys.stdin.readline()
"""


def _input_only(x, y, w, h, *flags):
    """An override-redirect InputOnly window of this process's own client at x, y, w x h: (process, its id)."""
    proc = subprocess.Popen([sys.executable, "-c", INPUT_ONLY, str(x), str(y), str(w), str(h), *flags],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    line = proc.stdout.readline().split()
    assert line[:1] == ["mapped"], line
    return proc, int(line[1])


def _covered_by(target, area, *windows, without=None, says=None):
    """Whether the stream of ``target`` will not start, given ``area``, with ``windows`` ((x, y, w, h, *flags)) made
    first, in order, each by a process of its own. Flag "frame" frames ``target``; "in" makes the window inside the
    one made before. ``says``: words the helper's error must have."""
    procs, made = [], None
    for x, y, w, h, *flags in windows:
        flags = [f"frame={target['id']}" if f == "frame" else f"in={made}" if f == "in" else f for f in flags]
        proc, made = _input_only(x, y, w, h, *flags)
        procs.append(proc)
    try:
        time.sleep(0.2)
        try:
            extra = ["--without", without] if without else None
            ss.ScreenStream(window_id=target["id"], cover_area=area, extra_args=extra).start().close()
        except ss.ScreenStreamError as error:
            assert "covered" in str(error), error
            assert says is None or says in str(error), error
            return True
        return False
    finally:
        for proc in procs:
            proc.kill()
            proc.wait()


def test_another_clients_input_only_window_over_the_area_counts_and_beside_it_does_not(target):
    assert _covered_by(target, AREA, (170, 190, 40, 30), says="InputOnly")  # over the area: it would take the click
    assert not _covered_by(target, AREA, (320, 110, 40, 30))  # over the target, outside the area
    assert _covered_by(target, None, (320, 110, 40, 30))  # without an area: anywhere over the window


def test_an_input_only_window_inside_another_top_level_is_not_looked_at(target):
    # GTK's 1x1 focus window at its top level's -1,-1: the top level (60x40 at 250,200) lies beside the area, its
    # focus window at 249,199 over the area's last column. Only the top level is a window over the target.
    assert not _covered_by(target, AREA, (250, 200, 0, 0, "focus"))


@pytest.fixture
def bare_server(monkeypatch):
    """An X server of its own with no window manager, DISPLAY set to it: a client of a test can claim to be one."""
    xvfb = shutil.which("Xvfb")
    if not xvfb:
        pytest.skip("needs Xvfb")
    read, write = os.pipe()
    server = subprocess.Popen([xvfb, "-displayfd", str(write), "-screen", "0", "800x600x24", "-nolisten", "tcp"],
                              pass_fds=(write,), stderr=subprocess.DEVNULL)
    os.close(write)
    try:
        number = os.read(read, 16).decode().strip()
        assert number, "Xvfb did not start"
        monkeypatch.setenv("DISPLAY", f":{number}")
        proc, target_id = _strip(100, 100, 300, 200, "target")
        try:
            yield {"id": target_id, "x": 100, "y": 100}
        finally:
            proc.kill()
            proc.wait()
    finally:
        os.close(read)
        server.kill()
        server.wait()


# A test client plays the window manager: it frames the target ("frame"), claims root's _NET_SUPPORTING_WM_CHECK
# ("wm") and maps an InputOnly window over the area, as KWin's screen edges and Xfwm4's resize handles are. One
# window manager per test: the target goes back to root when it exits, which is another desktop.

def test_the_window_managers_own_input_only_window_over_the_area_does_not_count(bare_server):
    assert not _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame"))


def test_a_client_that_claims_to_be_the_window_manager_but_did_not_frame_the_target_counts(bare_server):
    # One client framed the target; another sets _NET_SUPPORTING_WM_CHECK, as any client can, to look like it.
    assert _covered_by(bare_server, AREA, (700, 500, 1, 1, "frame"), (170, 190, 40, 30, "wm"), says="InputOnly")


def test_another_clients_window_inside_the_window_managers_input_only_window_counts(bare_server):
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame"), (0, 0, 10, 10, "in"), says="InputOnly")


def test_with_no_frame_around_the_target_every_input_only_window_over_it_counts(bare_server):
    # The window manager's own, too: with no frame the window manager cannot be told (override-redirect targets,
    # window managers that do not reparent).
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm"))


def test_an_input_only_window_whose_owner_cannot_be_read_counts(bare_server):
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame"), without="X-Resource")


def test_with_no_window_manager_every_input_only_window_over_the_area_counts(bare_server):
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30))


def test_the_window_managers_input_only_window_with_more_windows_inside_than_are_read_counts(bare_server):
    # Up to OWN_MOST (256) windows of the tree are read; with more, not every owner is known, so it counts.
    # 255 inside and itself: 256 windows, all read; one more and the tree is not all read.
    assert not _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame", "kids=255"))
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame", "kids=256"))


def test_a_target_more_levels_below_its_frame_than_are_read_has_every_input_only_window_count(bare_server):
    # The frame is found by walking up at most OWN_MOST levels; deeper, the window manager is not told.
    # depth=255: the target and 255 windows up to the frame, 256 reads; one level more is past the cap.
    assert not _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame", "depth=255"))
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame", "depth=256"))


def test_a_target_nested_deeper_than_are_read_has_every_input_only_window_count(bare_server):
    assert _covered_by(bare_server, AREA, (170, 190, 40, 30, "wm", "frame", "depth=300"))  # past OWN_MOST (256)
