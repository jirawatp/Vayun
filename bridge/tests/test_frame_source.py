"""frame_source: which opener this machine has; where there is none, the area mode reads the driver."""

from openskydive_bridge import frame_source, screen_stream
from openskydive_bridge.area_stream import open_window_stream


def test_on_linux_the_screen_stream_where_offered_else_why_not(monkeypatch):
    asked = []
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: asked.append(args) or None)
    assert frame_source.opener("linux") == (open_window_stream, "screen stream") and asked == [("linux",)]
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: "a Wayland session")
    assert frame_source.opener("linux") == (None, "a Wayland session")


def test_on_linux_the_window_is_taken_by_itself(monkeypatch):
    from openskydive_bridge import area_stream

    opened = []

    class Module:
        ScreenStreamError = screen_stream.ScreenStreamError
        LINUX_RULES = screen_stream.LINUX_RULES

        @staticmethod
        def offered():
            return None

        @staticmethod
        def list_windows():
            return [{"id": 7, "app": "XTerm", "title": "t", "x": 1, "y": 2, "width": 80, "height": 40}]

        class ScreenStream:
            rules = screen_stream.LINUX_RULES  # the helper's cover rules, as the bridge needs them on Linux

            def __init__(self, **kw):
                opened.append(kw)

            def start(self):
                return self

    caption = 'Window 0: "t", App: "XTerm"'
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    assert isinstance(area_stream.open_window_stream(caption, "t", (80, 40), module=Module), area_stream.WindowStream)
    assert opened[-1]["region"] is None and opened[-1]["window_id"] == 7  # the window by itself, not its place
    assert not any(k.startswith("cover") for k in opened[-1])  # the Linux helper reads no windows over the area
    monkeypatch.setattr(area_stream.sys, "platform", "darwin")
    assert isinstance(area_stream.open_window_stream(caption, "t", (80, 40), module=Module, system="darwin"),
                      area_stream.CoveredWindowStream)
    assert opened[-1]["region"] is None and opened[-1]["cover_area"] == (1.0, 2.0, 80.0, 40.0)  # macOS (``MODE``)


def test_on_windows_the_screen_stream_where_its_helper_is_else_why_not(monkeypatch):
    asked = []
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: asked.append(args) or None)
    assert frame_source.opener("win32") == (open_window_stream, "screen stream")
    assert asked == [("win32",)]
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: "the helper is not built")
    assert frame_source.opener("win32") == (None, "the helper is not built")


def test_on_macos_the_screen_stream_where_its_helper_is_else_why_not(monkeypatch):
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: None)
    assert frame_source.opener("darwin") == (open_window_stream, "screen stream")
    monkeypatch.setattr(screen_stream, "offered", lambda *args, **kwargs: "the helper is not built")
    assert frame_source.opener("darwin") == (None, "the helper is not built")
