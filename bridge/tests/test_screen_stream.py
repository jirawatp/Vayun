"""The screen stream's reader, against a stand-in helper with synthetic frames (and the real helper when it is built)."""

import os
import plistlib
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

from openskydive_bridge import screen_stream as ss

pytestmark = pytest.mark.skipif(sys.platform == "win32", reason="POSIX shared memory")
STAND_IN = Path(__file__).with_name("screen_stream_stand_in.py")
IDLE_WITHIN = 2.0  # s: how long a test waits for the stand-in's first idle callback


@pytest.fixture
def helper(tmp_path):
    """An executable that runs the stand-in with this interpreter."""
    path = tmp_path / "stand-in"
    path.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{STAND_IN}" "$@"\n')
    path.chmod(0o755)
    return path


def stream(helper, *extra, region=(100.0, 200.0, 4.0, 2.0), size=(8, 4), window_id=None, fps=200, **kw):
    return ss.ScreenStream(region=region, window_id=window_id, fps=fps, helper=helper, synthetic=size,
                           extra_args=list(extra), **kw)


# -- where it is offered --------------------------------------------------------------


def test_offered_on_macos_linux_x11_and_windows_only(tmp_path, helper):
    assert ss.offered("freebsd") == "the screen stream is offered on macOS, on Linux under X11 and on Windows only"
    missing = tmp_path / "nothing"
    assert "not built" in ss.offered("darwin", missing) and "scripts/build-screen-stream.sh" in ss.offered("darwin", missing)
    x11 = {"DISPLAY": ":99", "XDG_SESSION_TYPE": "x11"}
    assert ss.offered("linux", helper, env=x11) is None
    assert "not built" in ss.offered("linux", missing, env=x11)
    for env in ({"DISPLAY": ":0", "WAYLAND_DISPLAY": "wayland-0"}, {"DISPLAY": ":0", "XDG_SESSION_TYPE": "wayland"},
                {}):
        assert "X11 only" in ss.offered("linux", helper, env=env)
    assert "not built" in ss.offered("win32", missing)
    assert "scripts/build-screen-stream-win.ps1" in ss.offered("win32", missing)
    built = tmp_path / "vayun-screen-stream.exe"
    built.write_bytes(b"")
    built.chmod(0o755)
    assert ss.offered("win32", built) is None


def test_the_linux_helper_is_looked_for_in_its_own_place(monkeypatch):
    monkeypatch.delenv(ss.ENV, raising=False)
    assert ss.helper_path("linux") == ss.DEFAULT_HELPER_LINUX and ss.DEFAULT_HELPER_LINUX.parts[-3:] == ("native", "linux", ss.EXE)
    assert ss.helper_path("darwin") == ss.DEFAULT_HELPER
    monkeypatch.setenv(ss.ENV, "/opt/helper")
    assert ss.helper_path("linux") == Path("/opt/helper")


def test_each_system_has_its_own_helper(monkeypatch):
    monkeypatch.delenv(ss.ENV, raising=False)
    assert ss.helper_path("darwin") == ss.DEFAULT_HELPER
    assert ss.helper_path("win32") == ss.DEFAULT_HELPER_WINDOWS
    assert ss.DEFAULT_HELPER_WINDOWS.parts[-3:] == ("native", "screen-stream-win", "vayun-screen-stream.exe")
    monkeypatch.setenv(ss.ENV, "/elsewhere/helper")
    assert ss.helper_path("win32") == Path("/elsewhere/helper")


def test_the_installed_windows_app_runs_the_helper_it_ships(monkeypatch, tmp_path):
    """Measured on Windows Server 2025 with main 8475c21's build-exe.ps1: the installed bridge looked for the helper at
    ``<app>/build/native/screen-stream-win`` (a checkout's place), which an installed app has not, so the area mode
    never streamed. The app ships it beside its bridge, ``<app>/bridge/screen-stream-win``, and runs that one."""
    monkeypatch.delenv(ss.ENV, raising=False)
    module = tmp_path / "bridge" / "openskydive_bridge" / "screen_stream.py"
    module.parent.mkdir(parents=True)
    module.write_text("")
    shipped = tmp_path / "bridge" / "screen-stream-win" / ss.EXE_WINDOWS
    assert ss.windows_app_helper(module) == shipped
    assert ss.helper_path("win32", module_file=module) == ss.DEFAULT_HELPER_WINDOWS  # not shipped: a checkout's build
    shipped.parent.mkdir()
    shipped.write_bytes(b"")
    assert ss.helper_path("win32", module_file=module) == shipped
    monkeypatch.setenv(ss.ENV, "/elsewhere/helper")
    assert ss.helper_path("win32", module_file=module) == Path("/elsewhere/helper")


def test_the_windows_installer_ships_the_helper_and_checks_the_bridge_runs_it():
    """build-exe.ps1 builds the helper, puts it where windows_app_helper looks, and fails when the built app's bridge
    would not run it (check_runtime.py with VAYUN_CHECK_SCREEN_STREAM, as build-dmg.sh does)."""
    import json

    root = Path(__file__).resolve().parents[2]
    build = (root / "scripts" / "build-exe.ps1").read_text()
    conf = json.loads((root / "src-tauri" / "tauri.screen-stream-win.conf.json").read_text())
    assert "build-screen-stream-win.ps1" in build and "tauri.screen-stream-win.conf.json" in build
    assert "VAYUN_CHECK_SCREEN_STREAM" in build
    resources = conf["bundle"]["resources"]
    assert resources == {"../build/native/screen-stream-win/" + ss.EXE_WINDOWS: "bridge/screen-stream-win/" + ss.EXE_WINDOWS}
    check = (root / "scripts" / "check_runtime.py").read_text()
    assert "windows_app_helper" in check


def test_the_installed_linux_app_runs_the_helper_it_ships(monkeypatch, tmp_path):
    """Read on main a41a7c7: build-linux.sh neither built nor packaged the helper, and the installed bridge
    (/usr/lib/vayun/bridge) looked for it at a checkout's place, ``build/native/linux``, so the area mode never
    streamed from the .deb. The package ships it beside its bridge, ``bridge/screen-stream-linux``, and runs that one."""
    monkeypatch.delenv(ss.ENV, raising=False)
    module = tmp_path / "bridge" / "openskydive_bridge" / "screen_stream.py"
    module.parent.mkdir(parents=True)
    module.write_text("")
    shipped = tmp_path / "bridge" / "screen-stream-linux" / ss.EXE
    assert ss.linux_app_helper(module) == shipped
    assert ss.helper_path("linux", module_file=module) == ss.DEFAULT_HELPER_LINUX  # not shipped: a checkout's build
    shipped.parent.mkdir()
    shipped.write_bytes(b"")
    assert ss.helper_path("linux", module_file=module) == shipped
    monkeypatch.setenv(ss.ENV, "/elsewhere/helper")
    assert ss.helper_path("linux", module_file=module) == Path("/elsewhere/helper")


def test_the_linux_package_ships_the_helper_needs_its_libraries_and_checks_the_bridge_runs_it():
    """build-linux.sh builds the helper, puts it where linux_app_helper looks, makes the .deb depend on the libraries
    it links, and fails when the package's bridge would not run it (check_runtime.py with
    VAYUN_CHECK_SCREEN_STREAM, on the unpacked .deb)."""
    import json
    import re

    root = Path(__file__).resolve().parents[2]
    build = (root / "scripts" / "build-linux.sh").read_text()
    conf = json.loads((root / "src-tauri" / "tauri.screen-stream-linux.conf.json").read_text())
    assert "scripts/build-screen-stream.sh" in build and "tauri.screen-stream-linux.conf.json" in build
    assert build.index("build-screen-stream.sh") < build.index("npx tauri build")
    assert re.search(r"VAYUN_CHECK_SCREEN_STREAM=1\s*\\?\s*\"\$bridge/runtime/bin/python3\"", build)
    assert conf["bundle"]["resources"] == {"../build/native/linux/" + ss.EXE: "bridge/screen-stream-linux/" + ss.EXE}
    helper_build = (root / "scripts" / "build-screen-stream.sh").read_text()
    libs = re.search(r'LIBS="([^"]+)"', helper_build).group(1).split()
    runtime = {"x11": "libx11-6", "xext": "libxext6", "xcomposite": "libxcomposite1", "xdamage": "libxdamage1"}
    dev = {"x11": "libx11-dev", "xext": "libxext-dev", "xcomposite": "libxcomposite-dev", "xdamage": "libxdamage-dev"}
    packages = (root / "scripts" / "linux-packages.txt").read_text().split()
    for lib in libs:
        assert runtime[lib] in build, lib  # the .deb's Depends
        assert dev[lib] in packages, lib  # what building it needs
    assert "linux_app_helper" in (root / "scripts" / "check_runtime.py").read_text()


def test_on_windows_times_are_query_performance_counter_nanoseconds(monkeypatch):
    """No clock_gettime there: the clock of the helper's capture times (QueryPerformanceCounter), as perf_counter_ns."""
    monkeypatch.setattr(ss.sys, "platform", "win32")
    monkeypatch.setattr(ss.time, "perf_counter_ns", lambda: 123_456_789)
    assert ss.now_ns() == 123_456_789


def test_on_windows_the_shared_memory_is_the_helpers_named_mapping_opened_read_only(monkeypatch):
    monkeypatch.setattr(ss.sys, "platform", "win32")
    assert ss._shm_name().startswith("Local\\osss")
    opened = []
    monkeypatch.setattr(ss.mmap, "mmap", lambda *args, **kwargs: opened.append((args, kwargs)) or "mapping")
    assert ss._map_shared("Local\\osss1_ab", 4096) == "mapping"
    assert opened == [((-1, 4096), {"tagname": "Local\\osss1_ab", "access": ss.mmap.ACCESS_READ})]


def test_a_capture_without_a_helper_does_not_start(tmp_path, monkeypatch):
    monkeypatch.setenv(ss.ENV, str(tmp_path / "nothing"))
    with pytest.raises(ss.ScreenStreamUnavailable):
        ss.ScreenStream(region=(0, 0, 10, 10)).start()
    with pytest.raises(ss.ScreenStreamUnavailable):
        ss.list_windows()


def test_it_wants_a_region_or_a_window():
    with pytest.raises(ValueError):
        ss.ScreenStream()


# -- frames ---------------------------------------------------------------------------


def test_latest_and_wait_newer(helper):
    with stream(helper) as s:
        assert (s.width, s.height, s.region, s.scale, s.mode) == (8, 4, (100.0, 200.0, 4.0, 2.0), (2.0, 2.0), "region")
        first = s.wait_newer(0, timeout=5)
        assert first is not None and first.seq >= 1
        assert len(first.pixels) == 8 * 4 * 4
        newer = s.wait_newer(first.seq, timeout=5)
        assert newer.seq > first.seq
        assert newer.bgr(7, 3) == (newer.seq & 0xFF, (newer.seq >> 8) & 0xFF, 0x7F)
        assert newer.arrival_ns <= newer.publish_ns <= newer.read_ns
        assert 0 <= newer.age_ms() < 5000
        assert s.latest().seq >= newer.seq
        assert newer.window is None


def test_a_still_screen_brings_no_newer_frame(helper):
    with stream(helper, "--frames", "2") as s:
        last = s.wait_newer(1, timeout=5)
        assert last.seq == 2
        started = time.monotonic()
        assert s.wait_newer(2, timeout=0.3) is None
        assert time.monotonic() - started >= 0.29
        assert s.latest().seq == 2  # the newest frame is still the one on screen


def test_the_frame_as_an_image(helper):
    pytest.importorskip("PIL")
    with stream(helper) as s:
        frame = s.wait_newer(0, timeout=5)
        image = frame.image()
        assert image.size == (8, 4) and image.mode == "RGB"
        assert image.getpixel((0, 0)) == (0x7F, (frame.seq >> 8) & 0xFF, frame.seq & 0xFF)


def test_the_frame_as_an_array(helper):
    pytest.importorskip("numpy")
    with stream(helper) as s:
        frame = s.wait_newer(0, timeout=5)
        assert frame.array().shape == (4, 8, 4)
        assert tuple(frame.array()[2, 5, :3]) == frame.bgr(5, 2)


# -- failures -------------------------------------------------------------------------


def test_no_screen_recording(helper):
    with pytest.raises(ss.ScreenRecordingPermission, match="Grant Screen Recording") as raised:
        stream(helper, "--fail", "permission").start()
    assert isinstance(raised.value, PermissionError) and "exit 3" in str(raised.value)


def test_a_refused_region(helper):
    with pytest.raises(ss.ScreenStreamError, match="not inside any display") as raised:
        stream(helper, "--fail", "usage").start()
    assert not isinstance(raised.value, ss.ScreenRecordingPermission)


def test_a_helper_that_never_starts_is_stopped(helper):
    s = stream(helper, "--silent", start_timeout=0.5)
    with pytest.raises(ss.ScreenStreamError, match="did not start within 0.5 s"):
        s.start()
    assert s.pid is None and not s.alive


def test_a_helper_that_exits_mid_stream(helper):
    with stream(helper, "--exit-after", "3") as s:
        with pytest.raises(ss.ScreenStreamError, match="display was disconnected"):
            seq = 0
            for _ in range(50):
                frame = s.wait_newer(seq, timeout=2)
                seq = frame.seq if frame else seq
        with pytest.raises(ss.ScreenStreamError, match="display was disconnected"):
            s.wait_newer(seq, timeout=1)  # the same reason again, not a hang


def test_close_ends_the_helper_and_reads_after_it_say_so(helper):
    s = stream(helper).start()
    proc = s._proc
    s.wait_newer(0, timeout=5)
    s.close()
    s.close()
    assert proc.returncode is not None and not s.alive
    with pytest.raises(ss.ScreenStreamError, match="closed"):
        s.latest()
    with pytest.raises(ss.ScreenStreamError, match="closed"):
        s.wait_newer(0, timeout=0.1)


def test_close_from_another_thread_ends_a_wait(helper):
    s = stream(helper, "--frames", "1").start()
    s.wait_newer(0, timeout=5)
    got = []

    def wait():
        try:
            s.wait_newer(1, timeout=None)
        except ss.ScreenStreamError as error:
            got.append(error)

    waiter = threading.Thread(target=wait)
    waiter.start()
    time.sleep(0.1)
    s.close()
    waiter.join(timeout=2)
    assert not waiter.is_alive() and got and "closed" in str(got[0])


# -- the tracked window and coordinates -------------------------------------------------


def test_frames_carry_the_tracked_window_and_map_to_its_picture(helper):
    with stream(helper, "--window-script", "90,180,400,300,1", window_id=42) as s:
        assert s.window_id == 42
        assert s.start_window == ss.Window(90, 180, 400, 300, ss.WINDOW_ON_SCREEN)
        frame = s.wait_newer(0, timeout=5)
        assert frame.window.origin == (90, 180)
        # Frame pixel (2, 1) at scale 2 is screen point (101, 200.5): window picture (11, 20.5) at 1x.
        assert frame.to_screen(2, 1) == (101.0, 200.5)
        assert frame.to_window_picture(2, 1) == (11.0, 20.5)
        assert frame.to_window_picture(2, 1, picture_scale=0.5) == (5.5, 10.25)
        assert frame.from_window_picture(11.0, 20.5) == (2.0, 1.0)
        assert frame.from_window_picture(5.5, 10.25, picture_scale=0.5) == (2.0, 1.0)
        assert s.window_change() is None


@pytest.mark.parametrize("later, reason", [
    ("120,180,400,300,1", "the window moved from (90, 180) to (120, 180)"),
    ("90,180,500,300,1", "the window changed size from 400x300 to 500x300 points"),
    ("90,180,400,300,2", "the window is not on screen"),
    ("0,0,0,0,3", "the window was closed"),
    ("90,180,400,300,4", "another window is over it"),  # Linux: covered, its own pixels do not show it
])
def test_a_window_that_moves_changes_size_or_goes(helper, later, reason):
    with stream(helper, "--window-script", f"90,180,400,300,1;90,180,400,300,1;{later}", window_id=7) as s:
        seq = 0
        while seq < 3:
            seq = s.wait_newer(seq, timeout=5).seq
        assert s.window_change().startswith(reason)
        frame = s.latest()
        assert ss.window_change(s.start_window, frame.window).startswith(reason)


def test_a_frame_of_a_closed_or_untracked_window_does_not_map(helper):
    with stream(helper) as s:
        with pytest.raises(ValueError, match="no tracked window"):
            s.wait_newer(0, timeout=5).to_window_picture(1, 1)
    with stream(helper, "--window-script", "0,0,0,0,3", window_id=7) as s:
        with pytest.raises(ValueError):
            s.wait_newer(0, timeout=5).to_window_picture(1, 1)


def test_a_window_stream_maps_without_the_window_place():
    frame = ss.Frame(b"", 800, 600, 1, 0, 0, 0, 0, (300.0, 50.0, 400.0, 300.0), (2.0, 2.0), "window",
                     ss.Window(310, 60, 400, 300, ss.WINDOW_ON_SCREEN))
    assert frame.to_window_picture(200, 100) == (100.0, 50.0)
    assert frame.from_window_picture(100, 50) == (200.0, 100.0)
    assert frame.to_window_picture(200, 100, picture_scale=0.75) == (75.0, 37.5)


def test_coordinate_rules():
    region, scale = (1000.0, 100.0, 200.0, 100.0), (2.0, 2.0)
    assert ss.pixel_to_point(0, 0, region, scale) == (1000.0, 100.0)
    assert ss.pixel_to_point(399.5, 199.5, region, scale) == (1199.75, 199.75)
    for px, py in [(0, 0), (13.25, 7.5), (399.5, 199.5)]:
        assert ss.point_to_pixel(*ss.pixel_to_point(px, py, region, scale), region, scale) == (px, py)
    assert ss.point_to_window_picture(1050, 130, (1000, 100)) == (50, 30)
    assert ss.window_picture_to_point(50, 30, (1000, 100)) == (1050, 130)
    assert ss.point_to_window_picture(1050, 130, (1000, 100), 0.5) == (25, 15)
    assert ss.window_picture_to_point(25, 15, (1000, 100), 0.5) == (1050, 130)
    # A 1440x900 pt window whose picture (without rulers) came 1080x675 px.
    assert ss.picture_scale((1080, 675), (1440, 900)) == 0.75


def test_find_window():
    windows = [
        {"id": 1, "app": "Google Chrome", "title": "", "layer": 0, "x": 0, "y": 0, "width": 800, "height": 600},
        {"id": 2, "app": "Google Chrome", "title": "", "layer": 0, "x": 10, "y": 10, "width": 1000, "height": 700},
        {"id": 3, "app": "Google Chrome", "title": "", "layer": 25, "x": 0, "y": 0, "width": 800, "height": 600},
        {"id": 4, "app": "Notes", "title": "Notes", "layer": 0, "x": 0, "y": 0, "width": 800, "height": 600},
    ]
    assert ss.find_window(windows, "google chrome", size=(800, 600))["id"] == 1
    assert ss.find_window(windows, "Notes", title="Notes")["id"] == 4
    assert ss.find_window(windows, "Google Chrome") == "2 windows of Google Chrome match"
    assert ss.find_window(windows, "Safari") == "no on-screen window of Safari matches"


# -- the real helper, when built (macOS) --------------------------------------------------


def test_the_helper_publishes_the_app_in_front_and_a_stalled_one_is_not_believed(helper):
    from openskydive_bridge.area_stream import WindowStream

    with stream(helper, "--front-pid", "77", front_own="dev.own") as s:
        s.wait_newer(0, timeout=5)
        latest = s.front()
        assert latest.pid == 77 and not latest.own and 0 <= (ss.now_ns() - latest.ns) / 1e9 < 1
        assert WindowStream(s, (8, 4)).front() == (True, 77)
    with stream(helper, "--front-pid", "77", "--front-is-own", front_own="dev.own") as s:
        s.wait_newer(0, timeout=5)
        assert s.front().own and WindowStream(s, (8, 4)).front() == (True, None)
    with stream(helper, "--front-pid", "77", "--front-once", front_own="dev.own") as s:
        s.wait_newer(0, timeout=5)
        time.sleep(0.2)
        assert WindowStream(s, (8, 4)).front() == (False, None)  # read once, long ago: the system is asked
    with stream(helper) as s:
        s.wait_newer(0, timeout=5)
        assert s.front() is None  # not asked to publish it


@pytest.mark.skipif(os.environ.get("OSD_LIVE_FRONT_SWITCH") != "1" or ss.offered() is not None,
                    reason="switches the app in front on this desktop: OSD_LIVE_FRONT_SWITCH=1, macOS helper built")
def test_the_real_helper_follows_an_app_switch_within_the_gap():
    """Bring other apps to the front (``open -a``) while the helper runs, under load if OSD_LIVE_FRONT_LOAD=1:
    once lsappinfo names the new app, the helper's answer that WindowStream would use names it too, and every
    answer read is younger than FRONT_GAP. Prints the measured lag and stamp ages."""
    import statistics
    import subprocess

    from openskydive_bridge.area_stream import FRONT_GAP, WindowStream
    from openskydive_bridge.foreground import OWN_BUNDLE_ID, MacForeground

    load = []
    if os.environ.get("OSD_LIVE_FRONT_LOAD") == "1":
        load = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(os.cpu_count() or 4)]
    apps = os.environ.get("OSD_LIVE_FRONT_APPS", "TextEdit,Finder").split(",")
    lags, ages = [], []
    try:
        with ss.ScreenStream(region=(10, 20, 32, 16), synthetic=(64, 32), fps=60, front_own=OWN_BUNDLE_ID) as s:
            s.wait_newer(0, timeout=5)
            source = WindowStream(s, (64, 32))
            system = MacForeground()
            for app in apps * 3:
                before = system.front()
                subprocess.run(["open", "-a", app], check=True)
                end = time.monotonic() + 5
                while (truth := system.front()) in (before, None) and time.monotonic() < end:
                    pass
                if truth in (before, None):
                    continue  # already in front: no switch to follow
                seen = time.monotonic()
                while source.front() != (True, truth):
                    assert time.monotonic() < seen + FRONT_GAP, f"helper still names another app after {FRONT_GAP}s"
                    time.sleep(0.001)
                lags.append(time.monotonic() - seen)
                for _ in range(200):
                    latest = s.front()
                    ages.append((ss.now_ns() - latest.ns) / 1e9)
                    time.sleep(0.002)
    finally:
        for p in load:
            p.kill()
    assert len(lags) >= 3, "too few app switches seen"
    print(f"lag after lsappinfo: max {max(lags) * 1000:.1f} ms; stamp age p50 "
          f"{statistics.median(ages) * 1000:.1f} max {max(ages) * 1000:.1f} ms ({len(ages)} reads, load={bool(load)})")
    assert max(ages) < FRONT_GAP


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_real_helpers_front_app_is_the_one_launch_services_gives():
    """The helper's NSWorkspace answer against foreground.MacForeground (lsappinfo) on this Mac, the desktop as it is."""
    from openskydive_bridge.foreground import OWN_BUNDLE_ID, MacForeground

    with ss.ScreenStream(region=(10, 20, 32, 16), synthetic=(64, 32), fps=60, front_own=OWN_BUNDLE_ID) as s:
        s.wait_newer(0, timeout=5)
        time.sleep(0.1)
        latest = s.front()
        helper = None if latest.own or latest.pid <= 0 else latest.pid
        assert helper == MacForeground().front()


@pytest.mark.skipif(ss.offered() is not None, reason="the helper is not built here")
def test_the_real_helper_with_synthetic_frames():
    """The helper's own synthetic source (Swift on macOS, C on Linux): its layout and pipe as this reader reads them
    (no Screen Recording)."""
    with ss.ScreenStream(region=(10, 20, 32, 16), synthetic=(64, 32), fps=120) as s:
        assert (s.width, s.height, s.region, s.scale) == (64, 32, (10.0, 20.0, 32.0, 16.0), (2.0, 2.0))
        frame = s.wait_newer(0, timeout=5)
        newer = s.wait_newer(frame.seq, timeout=5)
        assert newer.seq > frame.seq and newer.bgr(63, 31) == (newer.seq & 0xFF,) * 3
        assert s.confirmed().seq >= newer.seq and s.confirmed().idle_count == 0
    assert ss.list_displays() and isinstance(ss.list_windows(), list)


# -- confirmations: complete and idle callbacks --------------------------------------------


def test_idle_callbacks_confirm_the_last_frame_is_still_current(helper):
    with stream(helper, "--idle-after", "2") as s:
        last = s.wait_newer(1, timeout=5)
        assert last.seq == 2
        assert s.wait_newer(2, timeout=0.2) is None  # idle callbacks bring no frame
        first = s.confirmed()
        time.sleep(0.1)
        later = s.confirmed()
        assert first.seq == later.seq == last.seq
        assert later.ns > first.ns >= last.arrival_ns and later.idle_count > first.idle_count > 0
        assert 0 <= later.age_ms() < 1000


def test_a_record_the_helper_is_writing_is_never_read_half_written(helper):
    """Read as fast as this process can, while the helper writes its records as fast as it can."""
    with stream(helper, "--idle-after", "2", fps=20000, window_id=7, front_own="test.app", cover_area=(0, 0, 10, 10)) as s:
        assert s.wait_newer(1, timeout=5).seq == 2
        until = time.monotonic() + 1.5
        while time.monotonic() < until:
            read = s.confirmed(), s.front(), s.cover()
            assert None not in read and all(record.ns for record in read), read


def test_after_a_callback_whose_frame_was_not_published_idle_callbacks_vouch_for_nothing(helper):
    """Review: a frame received but not published (no pixels, another status), then idle callbacks: those are idle
    relative to the unpublished frame, so they must not confirm the last published one."""
    from openskydive_bridge.area_stream import WindowStream

    with stream(helper, "--idle-after", "2", "--unpublished-before-idle") as s:
        last = s.wait_newer(1, timeout=5)
        source = WindowStream(s, (8, 4))
        shot = source.next(1, 5)
        assert last.seq == shot.seq == 2
        # Wait for the idle callbacks rather than a fixed 0.1 s: a slow runner may not have sent one yet (CI run
        # 50501552732). The verdict on the sample is unchanged.
        deadline = time.monotonic() + IDLE_WITHIN
        latest = s.confirmed()
        while latest.idle_count == 0 and time.monotonic() < deadline:
            time.sleep(0.01)
            latest = s.confirmed()
        assert latest.seq == 0 and latest.idle_count > 0  # idle callbacks came, vouching for nothing
        assert source.again(2) is None


def test_complete_frames_confirm_themselves(helper):
    with stream(helper) as s:
        frame = s.wait_newer(0, timeout=5)
        confirmed = s.confirmed()
        assert confirmed.seq >= frame.seq and confirmed.idle_count == 0 and confirmed.ns >= frame.arrival_ns


def test_no_confirmation_before_the_first_callback(helper):
    with stream(helper, "--no-frames") as s:
        time.sleep(0.1)
        assert s.confirmed() is None and s.latest() is None


# -- windows over the area (cover) ----------------------------------------------------------


def test_the_helper_publishes_the_windows_over_the_area(helper):
    with stream(helper, window_id=5, cover_area=(100.0, 200.0, 4.0, 2.0), cover_own="dev.own") as s:
        s.wait_newer(0, timeout=5)
        latest = s.cover()
        assert latest.state == ss.COVER_CLEAR and latest.why() is None and 0 <= (ss.now_ns() - latest.ns) / 1e9 < 1
    with stream(helper, "--cover-script", "2,3", window_id=5, cover_area=(100.0, 200.0, 4.0, 2.0)) as s:
        s.wait_newer(0, timeout=5)
        latest = s.cover()
        assert latest.state == ss.COVER_COVERED and (latest.count, latest.window, latest.pid) == (3, 900, 901)
        assert latest.why() == "another window is over the area (window 900 of process 901 and 2 more)"
    with stream(helper, window_id=5) as s:
        s.wait_newer(0, timeout=5)
        assert s.cover() is None  # not asked to publish it


def test_a_cover_area_is_passed_to_the_helper_and_wants_the_window_it_is_in(helper):
    s = stream(helper, window_id=5, cover_area=(1, 2, 3, 4), cover_own="dev.own", cover_pass=("ring", "ink"))
    assert s._args[s._args.index("--cover-area") + 1] == "1.0,2.0,3.0,4.0"
    assert [s._args[i + 1] for i, a in enumerate(s._args) if a == "--cover-pass"] == ["ring", "ink"]
    assert s._args[s._args.index("--cover-own") + 1] == "dev.own"
    with pytest.raises(ValueError):
        stream(helper, cover_area=(1, 2, 3, 4))


def test_what_each_cover_state_says():
    assert ss.Cover(ss.COVER_CLEAR, 0).why() is None
    assert ss.Cover(ss.COVER_COVERED, 0, 1, 7, 8).why() == "another window is over the area (window 7 of process 8)"
    assert ss.Cover(ss.COVER_OFF_DISPLAY, 0).why() == "the area is not all on one display"
    assert "not on screen" in ss.Cover(ss.COVER_NO_WINDOW, 0).why()
    assert "unknown cover state 9" in ss.Cover(9, 0).why()  # never taken for "nothing over it"


def test_a_one_shot_cover_read_and_its_failures(monkeypatch):
    asked = []

    def answer(said):
        def run(flags, helper, timeout):
            asked.append((flags, timeout))
            if isinstance(said, Exception):
                raise said
            return said
        return run

    monkeypatch.setattr(ss, "_list", answer({"state": 2, "count": 1, "window": 7, "pid": 8, "over": []}))
    got = ss.read_cover(42, (1, 2, 3, 4), "dev.own", timeout=0.5)
    assert (got.state, got.count, got.window, got.pid) == (2, 1, 7, 8) and got.ns <= ss.now_ns()
    assert asked[-1] == (["--list-cover", "42", "--cover-area", "1.0,2.0,3.0,4.0", "--cover-own", "dev.own"], 0.5)
    ss.read_cover(42, (1, 2, 3, 4), "dev.own", passes=("ring",))
    assert asked[-1][0][-2:] == ["--cover-pass", "ring"]
    for said in ({"state": 1}, ["x"], subprocess.CalledProcessError(5, "helper")):
        monkeypatch.setattr(ss, "_list", answer(said))
        with pytest.raises(ss.ScreenStreamError):
            ss.read_cover(42, (1, 2, 3, 4))
    monkeypatch.setattr(ss, "_list", answer(subprocess.TimeoutExpired("helper", 0.5)))
    with pytest.raises(subprocess.TimeoutExpired):  # the caller's timeout: area_stream takes it for "cannot tell"
        ss.read_cover(42, (1, 2, 3, 4))


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_real_helper_reads_the_windows_over_an_area():
    """The Swift helper on this Mac: an area on no display is said so, by the stream and by the one-shot read alike;
    the one-shot read of a real window's own area names only windows that overlap it (no Screen Recording needed)."""
    windows = [w for w in ss.list_windows() if w["layer"] == 0 and w["width"] > 50 and w["height"] > 50]
    if not windows:
        pytest.skip("no normal window on screen")
    target = windows[-1]  # the back-most: whatever is over it is named
    nowhere = (-100000.0, -100000.0, 10.0, 10.0)
    with ss.ScreenStream(region=(10, 20, 32, 16), window_id=target["id"], synthetic=(64, 32), fps=60,
                         cover_area=nowhere) as s:
        s.wait_newer(0, timeout=5)
        assert s.cover().state == ss.COVER_OFF_DISPLAY
    assert ss.read_cover(target["id"], nowhere).state == ss.COVER_OFF_DISPLAY
    own = (target["x"], target["y"], target["width"], target["height"])
    got = ss.read_cover(target["id"], own)
    assert got.state in (ss.COVER_CLEAR, ss.COVER_COVERED, ss.COVER_OFF_DISPLAY)
    if got.state == ss.COVER_COVERED:
        over = next(w for w in ss.list_windows() if w["id"] == got.window)
        assert over["x"] < own[0] + own[2] and own[0] < over["x"] + over["width"]
        assert over["y"] < own[1] + own[3] and own[1] < over["y"] + over["height"]


def test_a_torn_cover_read_is_retried_and_one_that_never_settles_is_an_error():
    """The helper's sequence lock: odd while it writes. A read that never sees it even and unchanged raises, which
    area_stream takes for "no read" (it asks the system), never for a state."""
    s = ss.ScreenStream.__new__(ss.ScreenStream)
    s._closed_reason = None
    s._mm = bytearray(ss.SLOT_TABLE)
    ss._COVER.pack_into(s._mm, ss._COVER_AT, 3, ss.COVER_CLEAR, 5, 0, 0, 0)  # odd: being written
    with pytest.raises(ss.ScreenStreamError):
        s.cover()
    ss._COVER.pack_into(s._mm, ss._COVER_AT, 4, ss.COVER_COVERED, 5, 1, 7, 8)
    assert s.cover() == ss.Cover(ss.COVER_COVERED, 5, 1, 7, 8)
    ss._COVER.pack_into(s._mm, ss._COVER_AT, 0, 0, 0, 0, 0, 0)
    assert s.cover() is None  # never written


def test_the_stand_in_publishes_a_window_that_is_not_on_screen(helper):
    from openskydive_bridge.area_stream import CoveredWindowStream

    with stream(helper, "--cover-script", "4,0", window_id=5, cover_area=(1, 2, 3, 4)) as s:
        s.wait_newer(0, timeout=5)
        assert s.cover().state == ss.COVER_NO_WINDOW
        assert CoveredWindowStream(s, (8, 4), ask_cover=lambda: pytest.fail("asked")).cover()[0] is False


def cover_test(tmp_path, desktop, *passes):
    import json

    path = tmp_path / "desktop.json"
    path.write_text(json.dumps(desktop))
    flags = [f for title in passes for f in ("--cover-pass", title)]
    out = subprocess.run([str(ss.helper_path()), "--cover-test", str(path), *flags], check=True, capture_output=True,
                         timeout=10)
    return json.loads(out.stdout)


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_real_helpers_cover_rules_on_made_up_desktops(tmp_path):
    """coverIn, the Swift rule itself: only Vayun's click-through overlays (its own windows with a --cover-pass
    title) are left out; overlap in negative and second-display coordinates; a window whose bounds cannot be read
    counts; an area across two displays, and a window not on screen, are never "nothing over it"."""
    main, left = [0, 0, 1710, 1107], [-1920, -200, 1920, 1080]
    area = [100, 100, 200, 200]

    def win(id, bounds, own=False, name=""):
        return {"id": id, "pid": 50 + id, "bounds": bounds, "own": own, "name": name}

    def run(windows, area=area, on_screen=True, displays=(main, left)):
        return cover_test(tmp_path, {"area": area, "on_screen": on_screen, "displays": list(displays),
                                     "windows": windows}, "Vayun ring", "Vayun ink")

    ring = win(1, [0, 0, 1710, 6], own=True, name="Vayun ring")
    ink = win(2, [0, 0, 1710, 1107], own=True, name="Vayun ink")
    assert run([ring, ink])["state"] == ss.COVER_CLEAR  # click-through overlays over the area: left out
    bar = win(3, [150, 150, 300, 40], own=True, name="Vayun")
    got = run([ring, ink, bar])
    assert (got["state"], got["count"], got["window"]) == (ss.COVER_COVERED, 1, 3)  # its own clickable bar counts
    assert run([win(4, [150, 150, 10, 10], name="Vayun ring")])["state"] == ss.COVER_COVERED  # another app's
    assert run([win(5, [0, 0, 100, 100]), win(6, [300, 300, 50, 50])])["state"] == ss.COVER_CLEAR  # edges touch only
    assert run([win(7, [299.5, 299.5, 10, 10])])["state"] == ss.COVER_COVERED  # half a point is over it
    assert run([win(8, None)])["state"] == ss.COVER_COVERED  # bounds unknown: counts
    on_left = [-800, -100, 200, 200]
    assert run([win(9, [-700, -50, 50, 50])], area=on_left)["window"] == 9  # negative coordinates
    assert run([win(10, [-900, -150, 50, 40])], area=on_left)["state"] == ss.COVER_CLEAR
    assert run([], area=[-100, 100, 200, 200])["state"] == ss.COVER_OFF_DISPLAY  # across two displays
    assert run([], area=[1600, 100, 200, 200], displays=(main,))["state"] == ss.COVER_OFF_DISPLAY  # partly off
    assert run([], on_screen=False)["state"] == ss.COVER_NO_WINDOW
    assert run([win(11, [150, 150, 10, 10])], on_screen=False)["state"] == ss.COVER_NO_WINDOW


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_rings_strips_over_an_area_at_the_screens_edge_are_left_out_and_another_apps_window_there_is_not(tmp_path):
    """The edge ring's four strips sit on the screen's edges (ring::strips: 6 points thick on this screen), so they are
    over the area whenever the window is maximized or the area reaches an edge. They are left out as Vayun's own
    click-through overlays, as on Linux after #129; a window of another app, or Vayun's clickable bar, in the
    same place still counts."""
    main = [0, 0, 1710, 1107]
    strips = [[0, 0, 1710, 6], [0, 1101, 1710, 6], [0, 6, 6, 1095], [1704, 6, 6, 1095]]  # top, bottom, left, right

    def run(windows, area):
        return cover_test(tmp_path, {"area": area, "on_screen": True, "displays": [main], "windows": windows},
                          "Vayun ring", "Vayun ink")

    def at(own, name):
        return [{"id": 20 + i, "pid": 70 + i, "bounds": r, "own": own, "name": name} for i, r in enumerate(strips)]

    whole = main  # a maximized window's area: every strip is over it
    top = [300, 0, 640, 640]  # an area touching the top edge: only the top strip is over it
    for area in (whole, top):
        assert run(at(True, "Vayun ring"), area)["state"] == ss.COVER_CLEAR
        got = run(at(False, "Vayun ring"), area)  # the same strips, but another app's windows
        assert got["state"] == ss.COVER_COVERED and got["window"] in (20, 21, 22, 23), got
        assert run(at(True, "Vayun"), area)["state"] == ss.COVER_COVERED  # Vayun's clickable bar's title
    other = {"id": 30, "pid": 90, "bounds": [400, 0, 100, 6], "own": False, "name": ""}  # another app's, at the edge
    got = run(at(True, "Vayun ring") + [other], top)
    assert (got["state"], got["window"]) == (ss.COVER_COVERED, 30), got


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_only_the_window_servers_window_at_the_cursor_level_is_left_out_as_the_pointer(tmp_path):
    """The mouse pointer is a window of WindowServer at the cursor level; it takes no clicks and sits over the area
    whenever the person leaves the pointer there (seen on the desktop: the loop stopped before its first click). It is
    left out only when both hold, as read: the layer is the cursor level and the owner is WindowServer. Not by its
    name or id: a window named "Cursor" or numbered 4 that is not both still counts, and so does one whose layer
    could not be read."""
    area = [100, 100, 200, 200]

    def win(id, layer=None, server=False, name="", bounds=(150, 150, 28, 40)):
        w = {"id": id, "pid": 167 if server else 900 + id, "bounds": list(bounds), "name": name,
             "window_server": server}
        if layer is not None:
            w["layer"] = layer
        return w

    def run(*windows):
        return cover_test(tmp_path, {"area": area, "on_screen": True, "displays": [[0, 0, 1710, 1107]],
                                     "windows": list(windows)})

    pointer = win(4, layer="cursor", server=True, name="Cursor")
    assert run(pointer)["state"] == ss.COVER_CLEAR
    assert run(win(5, layer="cursor", server=True))["state"] == ss.COVER_CLEAR  # no name read: the rule is the same
    got = run(pointer, win(6, layer="cursor", server=False, name="Cursor"))  # same level, another owner: counts
    assert (got["state"], got["count"], got["window"]) == (ss.COVER_COVERED, 1, 6)
    assert run(win(4, layer=25, server=True, name="Cursor"))["state"] == ss.COVER_COVERED  # WindowServer, other level
    assert run(win(4, layer=None, server=True, name="Cursor"))["state"] == ss.COVER_COVERED  # layer unread
    assert run(win(4, layer=0, server=False, name="Cursor"))["state"] == ss.COVER_COVERED  # a name is not enough
    got = run(pointer, win(7, layer=0, bounds=(200, 200, 50, 50)))  # the pointer over a real window: that one counts
    assert (got["state"], got["window"]) == (ss.COVER_COVERED, 7)


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_real_helper_refuses_an_area_that_is_not_four_finite_numbers():
    for bad in ("1,2,3", "nan,1,2,3", "1,2,inf,4", "1,,2,3", "1,2,3,4,5", "a,1,2,3", "1,2,0,4"):
        out = subprocess.run([str(ss.helper_path()), "--list-cover", "1", "--cover-area", bad], capture_output=True,
                             timeout=10)
        assert out.returncode == 2 and b"four finite numbers" in out.stderr, bad


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_real_helper_says_a_missing_window_is_not_on_screen():
    """For a window that is not there the system lists every on-screen window as "in front" of it (seen on the
    desktop): the helper says the window is not on screen rather than count them, or worse, none."""
    assert ss.read_cover(4_000_000_000, (100.0, 100.0, 50.0, 50.0)).state == ss.COVER_NO_WINDOW


# -- where the helper is found ---------------------------------------------------------------


def test_the_installed_app_runs_its_own_helper(tmp_path, monkeypatch):
    module = tmp_path / "Vayun.app" / "Contents" / "Resources" / "bridge" / "openskydive_bridge" / "screen_stream.py"
    module.parent.mkdir(parents=True)
    module.touch()
    expected = (tmp_path / "Vayun.app" / "Contents" / "Helpers" / ss.APP / "Contents" / "MacOS" / ss.EXE).resolve()
    assert ss.bundled_helper(module) == expected
    checkout = tmp_path / "checkout" / "bridge" / "openskydive_bridge" / "screen_stream.py"
    checkout.parent.mkdir(parents=True)
    checkout.touch()
    assert ss.bundled_helper(checkout) is None


def test_the_setting_comes_first_then_the_apps_copy_then_the_checkout(tmp_path, monkeypatch):
    monkeypatch.setenv(ss.ENV, str(tmp_path / "mine"))
    assert ss.helper_path() == tmp_path / "mine"
    monkeypatch.delenv(ss.ENV)
    monkeypatch.setattr(ss, "bundled_helper", lambda: tmp_path / "app-helper")
    assert ss.helper_path("darwin") == ss.support_helper()
    assert ss.support_helper().parts[-6:-3] == ("Application Support", "Vayun", ss.APP)
    assert ss.helper_path("linux") == ss.DEFAULT_HELPER_LINUX  # no app copy there: the checkout's build
    monkeypatch.setattr(ss, "bundled_helper", lambda: None)
    assert ss.helper_path("darwin") == ss.DEFAULT_HELPER


def _bundle(root, body=b"v1"):
    exe = root / ss.APP / "Contents" / "MacOS" / ss.EXE
    exe.parent.mkdir(parents=True, exist_ok=True)
    exe.write_bytes(b"#!/bin/sh\n" + body + b"\n")
    exe.chmod(0o755)
    (root / ss.APP / "Contents" / "Info.plist").write_bytes(body)
    return exe


def _copy(src, dst):
    shutil.copytree(src, dst, symlinks=True)


def _install(source, target, *, running=False, verify=None, copy=_copy):
    return ss.install_helper(source, target, running=lambda _: running, verify=verify or (lambda _: None), copy=copy)


def _left_over(target):
    return sorted(p.name for p in target.parents[3].iterdir())


def test_the_app_copies_its_helper_out_once_and_again_when_it_changes(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    checked = []
    ok = lambda bundle: checked.append(bundle) or None  # noqa: E731
    assert _install(source, target, verify=ok) is None
    assert target.read_bytes() == source.read_bytes() and os.access(target, os.X_OK) and len(checked) == 1
    assert _install(source, target, verify=ok) is None
    assert len(checked) == 1  # the same bytes: nothing copied
    _bundle(tmp_path / "app", b"v2")  # an app update
    assert _install(source, target, verify=ok) is None
    assert target.read_bytes().endswith(b"v2\n") and len(checked) == 2
    assert _left_over(target) == [ss.APP]  # no temporary or old folder left


def test_a_link_to_another_target_is_a_difference(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    (source.parents[1] / "Link").symlink_to("MacOS")
    _install(source, target)
    assert ss._same_tree(source.parents[2], target.parents[2])
    (source.parents[1] / "Link").unlink()
    (source.parents[1] / "Link").symlink_to("Info.plist")
    assert not ss._same_tree(source.parents[2], target.parents[2])
    assert _install(source, target) is None
    assert os.readlink(target.parents[1] / "Link") == "Info.plist"


def test_a_different_copy_that_is_running_is_neither_replaced_nor_used(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    _install(source, target)
    assert _install(source, target, running=True) is None  # the app's own helper, running: fine
    _bundle(tmp_path / "app", b"v2")
    why = _install(source, target, running=True)  # verify alone would pass it
    assert why.endswith("is not this app's helper runs from there; it is replaced once it has exited")
    assert target.read_bytes().endswith(b"v1\n")
    assert _install(source, target) is None and target.read_bytes().endswith(b"v2\n")  # once it has exited


def test_a_copy_that_does_not_verify_is_not_used(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    why = _install(source, target, verify=lambda _: "its signature does not verify")
    assert "cannot be used: its signature does not verify" in why
    assert not target.exists() and _left_over(target) == []


def test_a_copy_changed_after_it_was_copied_is_not_used(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")

    def swapped_then_signed(bundle):  # another program put in the copy, signed so that it verifies
        (bundle / "Contents" / "MacOS" / ss.EXE).write_bytes(b"#!/bin/sh\necho other\n")

    why = _install(source, target, verify=swapped_then_signed)
    assert why.endswith("cannot be used: it changed after it was copied")
    assert not target.exists() and _left_over(target) == []


def test_an_old_copy_stays_when_the_new_one_does_not_verify(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    _install(source, target)
    _bundle(tmp_path / "app", b"v2")
    assert "cannot be used" in _install(source, target, verify=lambda _: "bad")
    assert target.read_bytes().endswith(b"v1\n") and _left_over(target) == [ss.APP]


def test_a_failed_copy_leaves_nothing_behind(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")

    def half_copy(src, dst):
        _copy(src, dst)
        raise subprocess.TimeoutExpired("ditto", 30)

    assert "could not copy" in _install(source, target, copy=half_copy)
    assert _left_over(target) == []


def test_two_starts_copying_at_once_both_end_with_the_helper(tmp_path):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")

    def other_start_wins(src, dst):
        _copy(src, dst)
        _copy(src, target.parents[2])  # another start put the same copy in place meanwhile

    assert _install(source, target, copy=other_start_wins) is None
    assert target.read_bytes() == source.read_bytes() and _left_over(target) == [ss.APP]


def test_a_copy_moved_aside_by_another_start_meanwhile_is_no_failure(tmp_path, monkeypatch):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    _install(source, target)
    _bundle(tmp_path / "app", b"v2")
    rename = os.rename

    def other_start_first(src, dst):
        if Path(src) == target.parents[2] and Path(src).exists():
            shutil.rmtree(src)  # another start moved it aside after this one saw it
        rename(src, dst)

    monkeypatch.setattr(ss.os, "rename", other_start_first)
    assert _install(source, target) is None
    assert target.read_bytes().endswith(b"v2\n") and _left_over(target) == [ss.APP]


def test_a_failure_to_look_at_the_copy_is_a_reason_not_an_exception(tmp_path, monkeypatch):
    source = _bundle(tmp_path / "app")
    target = ss.support_helper(tmp_path / "support")
    _install(source, target)
    _bundle(tmp_path / "app", b"v2")

    def no_process_list(_):
        raise OSError("the process list could not be read")

    why = ss.install_helper(source, target, running=no_process_list, verify=lambda _: None, copy=_copy)
    assert "could not copy" in why and "process list" in why

    def unreadable(a, b):
        raise PermissionError("Permission denied")

    monkeypatch.setattr(ss, "_same_tree", unreadable)
    assert "could not copy" in _install(source, target)
    assert target.read_bytes().endswith(b"v1\n")


def test_a_process_list_that_cannot_be_read_raises_oserror(monkeypatch):
    import ctypes

    class Lib:
        def proc_listallpids(self, *_):
            return -1

    monkeypatch.setattr(sys, "platform", "darwin")
    monkeypatch.setattr(ctypes, "CDLL", lambda _: Lib())
    with pytest.raises(OSError, match="proc_listallpids"):
        ss._process_paths()


def test_running_means_this_executable_not_a_command_line_that_names_it(tmp_path):
    exe = _bundle(tmp_path / "app")
    link = tmp_path / "link"
    link.symlink_to(exe)
    assert ss._running(exe, paths=lambda: ["/bin/zsh", str(exe)])
    assert ss._running(exe, paths=lambda: [str(link)])  # the same file by another path
    assert not ss._running(exe, paths=lambda: ["/usr/bin/tail", str(exe) + "2", str(exe.parent)])


@pytest.mark.skipif(sys.platform != "darwin", reason="the process list is read through macOS libproc")
def test_the_process_list_has_a_program_started_here():
    sleeper = subprocess.Popen(["/bin/sleep", "30"])
    try:
        assert "/bin/sleep" in {os.path.realpath(p) for p in ss._process_paths()}
    finally:
        sleeper.kill()
        sleeper.wait()


@pytest.mark.skipif(sys.platform != "darwin", reason="codesign and ditto are macOS only")
def test_only_the_exact_identifier_verifies(tmp_path):
    def signed(root, identifier):
        exe = _bundle(root)
        shutil.copy("/usr/bin/true", exe)  # a Mach-O program, so the signature sits in the executable
        plistlib.dump({"CFBundleExecutable": ss.EXE, "CFBundleIdentifier": identifier},
                      (exe.parents[1] / "Info.plist").open("wb"))
        subprocess.run(["codesign", "--force", "-s", "-", "-i", identifier, str(exe.parents[2])],
                       check=True, capture_output=True)
        return exe.parents[2]

    assert ss._verify(signed(tmp_path / "a", ss.IDENTIFIER)) is None
    assert "does not verify" in ss._verify(signed(tmp_path / "b", ss.IDENTIFIER + "2"))
    assert "does not verify" in ss._verify(signed(tmp_path / "c", ss.IDENTIFIER[:-1]))
    source = tmp_path / "a" / ss.APP / "Contents" / "MacOS" / ss.EXE
    target = ss.support_helper(tmp_path / "support")
    assert ss.install_helper(source, target, running=lambda _: False) is None  # real ditto and codesign
    assert ss._verify(target.parents[2]) is None and _left_over(target) == [ss.APP]


@pytest.mark.skipif(sys.platform != "darwin", reason="codesign is macOS only")
def test_another_program_signed_as_the_helper_is_not_run_from_the_copys_place(tmp_path):
    """Signed as scripts/build-screen-stream.sh signs the helper ad-hoc (designated requirement: the identifier only),
    another program passes ``_verify``; while it runs from the copy's place it is not used."""
    def signed(root, program):
        exe = _bundle(root)
        shutil.copy(program, exe)
        plistlib.dump({"CFBundleExecutable": ss.EXE, "CFBundleIdentifier": ss.IDENTIFIER},
                      (exe.parents[1] / "Info.plist").open("wb"))
        subprocess.run(["codesign", "--force", "-s", "-", "-i", ss.IDENTIFIER,
                        f"-r=designated => identifier \"{ss.IDENTIFIER}\"", str(exe.parents[2])],
                       check=True, capture_output=True)
        return exe

    source = signed(tmp_path / "app", "/usr/bin/true")
    other = signed(tmp_path / "other", "/usr/bin/false")
    assert ss._verify(other.parents[2]) is None  # the identifier alone does not tell them apart
    target = ss.support_helper(tmp_path / "support")
    shutil.copytree(other.parents[2], target.parents[2], symlinks=True)
    why = ss.install_helper(source, target, running=lambda _: True)
    assert why is not None and "cannot be used" in why


def test_offered_in_the_app_copies_the_helper_first(tmp_path, monkeypatch):
    source = tmp_path / "bundled"
    source.write_text("x")
    source.chmod(0o755)
    calls = []
    monkeypatch.delenv(ss.ENV, raising=False)
    monkeypatch.setattr(ss, "bundled_helper", lambda: source)
    monkeypatch.setattr(ss, "install_helper", lambda s, t: calls.append((s, t)) or "could not copy (stand-in)")
    assert ss.offered("darwin") == "could not copy (stand-in)"
    assert calls == [(source, ss.support_helper())]


# -- the pipe read by a thread (Windows), run here against the stand-in -----------------------------


@pytest.fixture
def threaded(monkeypatch):
    monkeypatch.setattr(ss, "_PIPE_THREAD", True)


def test_through_a_reading_thread_frames_come_and_a_still_screen_brings_none(helper, threaded):
    with stream(helper, "--frames", "3") as s:
        assert s._pipe is not None
        first = s.wait_newer(0, timeout=5)
        assert first is not None and first.seq >= 1
        last = first
        while last.seq < 3:
            last = s.wait_newer(last.seq, timeout=5)
        started = time.monotonic()
        assert s.wait_newer(3, timeout=0.3) is None
        assert time.monotonic() - started >= 0.29


def test_through_a_reading_thread_a_helper_that_exits_says_why(helper, threaded):
    with stream(helper, "--exit-after", "3") as s:
        with pytest.raises(ss.ScreenStreamError, match="display was disconnected"):
            seq = 0
            for _ in range(50):
                frame = s.wait_newer(seq, timeout=2)
                seq = frame.seq if frame else seq


def test_through_a_reading_thread_a_helper_that_fails_or_never_starts(helper, threaded):
    with pytest.raises(ss.ScreenStreamError, match="not inside any display"):
        stream(helper, "--fail", "usage").start()
    s = stream(helper, "--silent", start_timeout=0.5)
    with pytest.raises(ss.ScreenStreamError, match="did not start within 0.5 s"):
        s.start()
    assert s.pid is None and not s.alive


def test_through_a_reading_thread_close_from_another_thread_ends_a_wait(helper, threaded):
    s = stream(helper, "--frames", "1").start()
    s.wait_newer(0, timeout=5)
    got = []

    def wait():
        try:
            s.wait_newer(1, timeout=None)
        except ss.ScreenStreamError as error:
            got.append(error)

    waiter = threading.Thread(target=wait)
    waiter.start()
    time.sleep(0.1)
    s.close()
    waiter.join(timeout=2)
    assert not waiter.is_alive() and got and "closed" in str(got[0])


# -- the helpers' layout --------------------------------------------------------------------------------------------


def test_every_helper_writes_the_layout_this_bridge_reads():
    """A helper left at an older layout is refused at start (``_map_header``), so its stream is never used."""
    import re

    native = Path(__file__).resolve().parents[1] / "native"
    swift = (native / "screen-stream" / "Sources" / "vayun-screen-stream" / "main.swift").read_text()
    linux = (native / "screen-stream-linux" / "screen_stream.c").read_text()
    windows = (native / "screen-stream-win" / "ScreenStream.cs").read_text()
    assert int(re.search(r"let kVersion: UInt32 = (\d+)", swift)[1]) == ss.VERSION
    assert int(re.search(r"let kSlotTable = (\d+)", swift)[1]) == ss.SLOT_TABLE
    assert int(re.search(r"^#define VERSION (\d+)u$", linux, re.M)[1]) == ss.VERSION
    assert int(re.search(r"^#define SLOT_TABLE (\d+)$", linux, re.M)[1]) == ss.SLOT_TABLE
    assert int(re.search(r"const uint Version = (\d+);", windows)[1]) == ss.VERSION
    assert int(re.search(r"const int SlotTable = (\d+),", windows)[1]) == ss.SLOT_TABLE


def test_the_windows_helper_never_publishes_a_capture_time_after_arrival():
    """WGC's SystemRelativeTime was measured about 23 ms after the frame's arrival: a capture time later than arrival
    would make a frame look fresher than it is, so the helper keeps the earlier of the two."""
    source = (Path(__file__).resolve().parents[1] / "native" / "screen-stream-win" / "ScreenStream.cs").read_text()
    taken = source.index("long capture = frame.SystemRelativeTime.Ticks * 100;")
    published = source.index("slots.Publish(capture, arrival", taken)
    assert "capture = Math.Min(capture, arrival);" in source[taken:published]


def test_shared_memory_of_another_layout_or_shorter_than_the_header_is_refused_as_a_layout():
    """``ScreenStreamLayout`` (not a plain start failure): on Linux the area mode then does not run (area_stream)."""

    def header(magic=ss.MAGIC, version=ss.VERSION, size=None):
        mm = bytearray(size if size is not None else max(ss._HEAD.size, ss._RULES_AT + 8))
        fields = (magic, version, 4, 2, 16, 0, 3, 0, 512, 32, 0.0, 0.0, 4.0, 2.0, 1.0, 1.0, 0, 0, 0, 7, 1)
        if len(mm) >= ss._HEAD.size:
            ss._HEAD.pack_into(mm, 0, *fields)
        stream = ss.ScreenStream.__new__(ss.ScreenStream)
        stream._mm = mm
        stream._map_header()
        return stream

    assert header().window_id == 7 and header().mode == "window"  # this layout reads
    for options in ({"magic": 0x12345678}, {"version": ss.VERSION + 1}, {"size": ss._HEAD.size - 1}, {"size": 0},
                    {"size": ss._RULES_AT + 7}):
        with pytest.raises(ss.ScreenStreamLayout):
            header(**options)


@pytest.mark.skipif(ss.offered() is not None or sys.platform != "darwin", reason="the macOS helper is not built here")
def test_the_docks_backdrop_is_not_over_the_area_but_its_bar_and_all_else_is(tmp_path):
    main, room = [0, 0, 1920, 1080], [8, 30, 1904, 960]

    def state(area=(130, 153, 640, 640), rooms=(room,), **window):
        backdrop = {"id": 18, "pid": 972, "bounds": main, "layer": "dock", "dock": True, **window}
        return cover_test(tmp_path, {"area": list(area), "displays": [main], "dock_room": list(rooms), "windows": [backdrop]})["state"]

    assert state() == ss.COVER_CLEAR
    assert state(area=(130, 700, 640, 300)) == ss.COVER_COVERED  # reaches the bar
    assert state(area=(2, 153, 640, 640)) == ss.COVER_COVERED  # at the edge a hidden Dock comes out of
    assert state(rooms=()) == ss.COVER_COVERED  # where the bar is cannot be told
    assert state(dock=False) == ss.COVER_COVERED  # another process at that level
    assert state(layer=25) == ss.COVER_COVERED  # the Dock's, at another level (Mission Control)
    assert state(layer=None) == ss.COVER_COVERED
    assert state(bounds=[100, 100, 800, 800]) == ss.COVER_COVERED  # the Dock's, but a menu or a stack
