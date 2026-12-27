"""shell_ui: whether the desktop shell's own UI (GNOME's overview, menus, switcher, lock screen) is open, asked
around every Linux cover read; over fakes (libX11's XGrabPointer, gdbus). Checked in a VM on GNOME 46 on Xorg."""

import subprocess
from types import SimpleNamespace

from openskydive_bridge import area_stream, screen_stream, shell_ui, x11

from .test_area_stream import _x11
from .test_x11 import FakeLib


class GrabLib(FakeLib):
    def __init__(self, answer=0, error=False):
        super().__init__()
        self.answer, self.error, self.calls = answer, error, []

    def XGrabPointer(self, display, window, owner, mask, pointer_mode, keyboard_mode, confine, cursor, time):  # noqa: N802
        self.calls.append(("grab", window, owner, mask, pointer_mode, keyboard_mode))
        if self.error:
            self.handler(display, None)
        return self.answer

    def XUngrabPointer(self, display, time):  # noqa: N802
        self.calls.append(("ungrab",))
        return 1

    def XSync(self, display, discard):  # noqa: N802
        self.calls.append(("sync",))
        return 1


def test_the_pointer_is_asked_for_on_the_root_and_let_go_at_once():
    lib = GrabLib(answer=x11.GRAB_SUCCESS)
    display = x11.Display(lib)
    assert display.pointer_taken() is False
    assert lib.calls == [("grab", display.root, 0, 0, 1, 1), ("ungrab",), ("sync",)]  # no events asked, nothing held
    for answer in (x11.ALREADY_GRABBED, x11.GRAB_FROZEN):
        lib = GrabLib(answer=answer)
        assert x11.Display(lib).pointer_taken() is True and ("ungrab",) not in lib.calls  # not ours to let go
    for answer in (2, 3):  # an invalid time, not viewable: not known
        assert x11.Display(GrabLib(answer=answer)).pointer_taken() is None
    assert x11.Display(GrabLib(error=True)).pointer_taken() is None  # an X error: not known
    closed = x11.Display(GrabLib())
    closed.close()
    assert closed.pointer_taken() is None
    lib = GrabLib()
    lib.XGrabPointer = lambda *args: (_ for _ in ()).throw(KeyboardInterrupt())  # it did not come back
    try:
        x11.Display(lib).pointer_taken()
    except KeyboardInterrupt:
        pass
    assert ("ungrab",) in lib.calls and ("sync",) in lib.calls  # let go to be sure


def test_gnome_is_told_by_xdg_current_desktop_and_a_session_that_does_not_say_is_not_told_apart():
    assert shell_ui.gnome({"XDG_CURRENT_DESKTOP": "ubuntu:GNOME"}) and shell_ui.gnome({"XDG_CURRENT_DESKTOP": "GNOME"})
    assert shell_ui.gnome({"XDG_CURRENT_DESKTOP": "GNOME-Flashback:GNOME"})  # no GNOME Shell there: see flashback()
    for desktop in ("KDE", "XFCE", "X-Cinnamon", "GNOME-Flashback-ish"):
        assert shell_ui.gnome({"XDG_CURRENT_DESKTOP": desktop}) is False, desktop
    for env in ({}, {"XDG_CURRENT_DESKTOP": ""}, {"XDG_CURRENT_DESKTOP": " : "}):
        assert shell_ui.gnome(env) is None, env


def gdbus(said="(<false>,)", code=0, raises=None, error=""):
    asked = []

    def run(args, **options):
        asked.append((args, options))
        if raises is not None:
            raise raises
        return SimpleNamespace(returncode=code, stdout=said + "\n", stderr=error)
    return run, asked


class Pointer:
    def __init__(self, taken=False, raises=None):
        self.taken, self.raises, self.closed = taken, raises, False

    def pointer_taken(self):
        if self.raises is not None:
            raise self.raises
        return self.taken

    def close(self):
        self.closed = True


def test_on_gnome_the_overview_is_asked_and_anything_but_a_clear_no_refuses():
    run, asked = gdbus()
    assert shell_ui.ShellCheck(Pointer(), on_gnome=True, run=run).overview() is None
    (args, options), = asked
    assert args[-3:] == ["org.freedesktop.DBus.Properties.Get", "org.gnome.Shell", "OverviewActive"]
    assert options["timeout"] == shell_ui.DBUS_WAIT
    run, _ = gdbus("(<true>,)")
    assert shell_ui.ShellCheck(Pointer(), on_gnome=True, run=run).overview() == (True, shell_ui.OVERVIEW)
    for run in (gdbus("(<true>,)", code=1)[0], gdbus("Error: AccessDenied")[0], gdbus("")[0],
                gdbus(raises=subprocess.TimeoutExpired("gdbus", 0.05))[0], gdbus(raises=FileNotFoundError())[0]):
        known, why = shell_ui.ShellCheck(Pointer(), on_gnome=True, run=run).overview()
        assert not known and "overview" in why


def test_off_gnome_the_overview_is_not_asked_and_a_session_that_does_not_say_is_asked():
    run, asked = gdbus("(<true>,)")
    assert shell_ui.ShellCheck(Pointer(), on_gnome=False, run=run).overview() is None and asked == []
    run, asked = gdbus("(<true>,)")
    assert shell_ui.ShellCheck(Pointer(), on_gnome=None, run=run).overview() == (True, shell_ui.OVERVIEW)
    for run in (gdbus(raises=FileNotFoundError())[0], gdbus("", code=1, error="Error: Cannot autolaunch D-Bus")[0]):
        known, why = shell_ui.ShellCheck(Pointer(), on_gnome=None, run=run).overview()  # unknown: no click
        assert not known and "overview" in why


def test_no_gnome_shell_on_the_bus_means_no_overview_only_on_gnome_flashback_and_refuses_elsewhere():
    # GNOME Flashback names itself and runs no GNOME Shell: org.gnome.Shell has no owner, so no overview can be open.
    # Anywhere else the bus asked may be the wrong one (autolaunched, a stale address, dbus-run-session, ssh -X):
    # GNOME Shell missing there says nothing about the real desktop, so no click.
    for name in shell_ui.NO_SHELL:
        error = f"Error: GDBus.Error:{name}: The name org.gnome.Shell was not provided"
        run, _ = gdbus("", code=1, error=error)
        assert shell_ui.ShellCheck(Pointer(), on_gnome=True, flashback=True, run=run).overview() is None
        for on_gnome in (True, None):
            run, _ = gdbus("", code=1, error=error)
            known, why = shell_ui.ShellCheck(Pointer(), on_gnome=on_gnome, run=run).overview()
            assert not known and "overview" in why, (name, on_gnome)
    # Only the error's own name counts, not the name quoted anywhere in the text.
    quoted = f"Error: GDBus.Error:org.freedesktop.DBus.Error.AccessDenied: not {shell_ui.NO_SHELL[0]}"
    for error in (quoted, "Error: GDBus.Error:org.freedesktop.DBus.Error.AccessDenied: no",
                  f"{shell_ui.NO_SHELL[0]}"):
        run, _ = gdbus("", code=1, error=error)
        known, why = shell_ui.ShellCheck(Pointer(), on_gnome=True, flashback=True, run=run).overview()
        assert not known, error


def test_gnome_flashback_is_told_only_by_its_own_name():
    assert shell_ui.flashback({"XDG_CURRENT_DESKTOP": "GNOME-Flashback:GNOME"})
    assert shell_ui.flashback({"XDG_CURRENT_DESKTOP": "gnome-flashback"})
    for env in ({}, {"XDG_CURRENT_DESKTOP": "GNOME"}, {"XDG_CURRENT_DESKTOP": "ubuntu:GNOME"},
                {"XDG_CURRENT_DESKTOP": "GNOME-Flashback-ish"}, {"XDG_CURRENT_DESKTOP": "KDE"}):
        assert not shell_ui.flashback(env), env


def test_the_pointer_held_by_another_refuses_and_an_unknown_answer_refuses():
    assert shell_ui.ShellCheck(Pointer(False), on_gnome=False).pointer() is None
    assert shell_ui.ShellCheck(Pointer(True), on_gnome=False).pointer() == (True, shell_ui.TAKEN)
    for pointer in (Pointer(None), Pointer(raises=x11.X11Error("lost")), None):
        known, why = shell_ui.ShellCheck(pointer, on_gnome=False).pointer()
        assert not known and "pointer" in why


class Shell:
    def __init__(self, overview=None, pointer=None):
        self.said = {"overview": overview, "pointer": pointer}
        self.asked, self.closed = [], False

    def overview(self):
        self.asked.append("overview")
        return self.said["overview"]

    def pointer(self):
        self.asked.append("pointer")
        return self.said["pointer"]

    def close(self):
        self.closed = True


def with_shell(shell, state=screen_stream.WINDOW_ON_SCREEN):
    source, tracked = _x11([(state, 0.004)])
    source._shell = shell
    return source, tracked


def test_on_linux_the_shells_ui_counts_as_over_the_area_and_unknown_as_unknown():
    shell = Shell()
    source, _ = with_shell(shell)
    known, why, age = source.cover()
    assert known and why is None and abs(age - 0.004) < 1e-6 and shell.asked == ["overview", "pointer"]
    source, tracked = with_shell(Shell(overview=(True, shell_ui.OVERVIEW)))
    assert source.cover() == (True, shell_ui.OVERVIEW, 0.0) and tracked.asked == 0  # not even the helper read
    assert with_shell(Shell(pointer=(True, shell_ui.TAKEN)))[0].cover() == (True, shell_ui.TAKEN, 0.0)
    for shell in (Shell(overview=(False, "no answer")), Shell(pointer=(False, "no answer"))):
        known, why, _ = with_shell(shell)[0].cover()
        assert not known and why == "no answer"
    shell = Shell(pointer=(True, shell_ui.TAKEN))  # a window over it already: said as such, the pointer not asked
    known, why, _ = with_shell(shell, screen_stream.WINDOW_COVERED)[0].cover()
    assert known and "another window" in why and shell.asked == ["overview"]


def test_the_shell_check_closes_with_the_stream():
    shell = Shell()
    source, tracked = with_shell(shell)
    tracked.close = lambda: (_ for _ in ()).throw(OSError("the helper is gone"))  # closed even when the stream fails
    try:
        source.close()
    except OSError:
        pass
    assert shell.closed


def test_on_linux_the_stream_is_opened_with_the_shell_check(monkeypatch):
    from .test_area_stream import Module, window

    shell = Shell()
    monkeypatch.setattr(area_stream, "own_app_pid", lambda: None)
    monkeypatch.setattr(area_stream.sys, "platform", "linux")
    monkeypatch.setattr(shell_ui, "open_check", lambda: shell)
    source = area_stream.open_window_stream('Window 0: "Board", App: Board', "Board", (600, 500), (100, 50, 300, 250),
                                            module=Module([window()]), system="linux")
    assert isinstance(source, area_stream.X11WindowStream) and source._shell is shell
