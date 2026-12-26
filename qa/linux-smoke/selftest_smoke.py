"""Offline self-test of smoke.py's placement and click-through checks, on a made-up X server. No display needed:
  bridge/.venv/bin/python qa/linux-smoke/selftest_smoke.py
"""
import asyncio
import ctypes
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import smoke  # noqa: E402

failures = []
W, H = 1920, 1080


def check(name, cond, detail=""):
    print(("PASS  " if cond else "FAIL  ") + name + (f"  ({detail})" if detail and not cond else ""))
    if not cond:
        failures.append(name)


class FakeX:
    """The pointer lands in whatever `under(x, y)` says: a window id, or 0 for none. With stuck=True a move does
    nothing, as when the fake motion is lost."""

    def __init__(self, under, stuck=False):
        self.under, self.at, self.stuck = under, (0, 0), stuck
        self.root = 1

    def pointer(self):
        return self.under(*self.at), *self.at

    def move(self, px, py):
        if not self.stuck:
            self.at = (px, py)


def strip(x, y, w, h):
    return {"title": smoke.ring.TITLES[0], "viewable": True, "rx": x, "ry": y, "width": w, "height": h}


class FakeRemote:
    """RemoteControl with no app behind it: begin() gives no answer for the first `silent` starts."""
    started = 0

    def __init__(self, open_link, accept_timeout):
        pass

    async def begin(self, goal, mode):
        from tests.mcp_reference.remote_control import NoAnswer
        FakeRemote.started += 1
        if FakeRemote.started <= FakeRemote.silent:
            raise NoAnswer()
        return {"task": "t", "mode": mode, "phase": "working"}

    async def close(self):
        pass


def begin_results(silent):
    FakeRemote.started, FakeRemote.silent = 0, silent
    saved = smoke.RemoteControl, smoke.wait_for, smoke.subprocess.run
    smoke.RemoteControl, smoke.wait_for = FakeRemote, lambda what, seconds, every=0.25: [{"title": "bar"}]
    smoke.subprocess.run = lambda *a, **k: None
    try:
        results = []
        asyncio.run(smoke.begin(Path("mcp.json"), None, results))
        return results
    finally:
        smoke.RemoteControl, smoke.wait_for, smoke.subprocess.run = saved


class Settable:
    """A function that takes attributes, as a ctypes function does (argtypes)."""

    def __init__(self, f):
        self.f = f

    def __call__(self, *args):
        return self.f(*args)


class FakeX11:
    """libX11 and libXext as linux_ring_check.X calls them, over a made-up window tree. A window in `closes` closes
    right after its own XQueryTree (so its XFetchName fails, as in CI run 50499049573); in `closes_when_listed`, as
    soon as its parent's XQueryTree has listed it; in `closes_after_name`, right after its name is read. A
    read of a closed window raises BadWindow (3) on it, as the X server does. With no error handler installed (X
    before the fix), the error ends the process, as Xlib's default handler does. `stray` adds one error that is not a
    window closing (BadAlloc, 11) on the first XFetchName."""

    def __init__(self, owner, windows, closes=(), closes_when_listed=(), closes_after_name=(), stray=False):
        self.owner, self.windows, self.closes, self.after_name = owner, windows, set(closes), set(closes_after_name)
        self.when_listed = set(closes_when_listed)
        self.closed, self.keep, self.stray = set(), [], stray
        self.XGetWindowAttributes = Settable(self._attributes)  # X sets its argtypes on each call

    def _error(self, w, code, request):
        if not hasattr(self.owner, "on_error"):
            raise SystemExit(f"X Error of failed request: code {code}, request {request} (Xlib's default handler)")
        self.owner.on_error(w, code, request)

    def _gone(self, w, request):
        if w in self.closed:
            self._error(w, 3, request)
            return True
        return False

    def XQueryTree(self, d, w, r, p, ch, n):
        if self._gone(w, 15):
            return 0
        kids = [k for k, v in self.windows.items() if v["parent"] == w]
        arr = (ctypes.c_ulong * max(1, len(kids)))(*kids)
        self.keep.append(arr)
        p._obj.value, n._obj.value = self.windows.get(w, {}).get("parent", 0), len(kids)
        ch._obj.contents = ctypes.cast(arr, ctypes.POINTER(ctypes.c_ulong)).contents
        self.closed |= self.when_listed & set(kids)
        if w in self.closes:
            self.closed.add(w)
        return 1

    def XFree(self, ptr):
        pass

    def XFetchName(self, d, w, out):
        if self.stray:
            self.stray = False
            self._error(0x99, 11, 20)
        if self._gone(w, 20):
            return 0
        if w in self.after_name:
            self.closed.add(w)
        out._obj.value = self.windows[w]["title"].encode() if w in self.windows else None
        return 1

    def _attributes(self, d, w, a):
        if self._gone(w, 3):
            return 0
        v = self.windows[w]
        a._obj.map_state, a._obj.width, a._obj.height = 2, v["rect"][2], v["rect"][3]
        return 1

    def XTranslateCoordinates(self, d, w, root, x0, y0, rx, ry, child):
        if self._gone(w, 40):
            return 0
        rx._obj.value, ry._obj.value = self.windows[w]["rect"][:2]
        return 1

    def XShapeGetRectangles(self, d, w, kind, count, order):
        if not self._gone(w, 128):
            count._obj.value = 0
        return None


def ring_x(**fake):
    """A linux_ring_check.X over FakeX11: four ring strips where ring.rs puts them, children of the root (1)."""
    x = smoke.ring.X.__new__(smoke.ring.X)
    x.errors, x.gone = [], set()
    windows = {0x500 + i: {"parent": 1, "title": smoke.ring.TITLES[0], "rect": r}
               for i, r in enumerate(smoke.edges(W, H))}
    lib = FakeX11(x, windows, **fake)
    x.x = x.ext = lib
    x.d, x.root = 1, 1
    return x


def vanishing():
    def run(**fake):
        x = ring_x(**fake)
        try:
            windows = smoke.ring.read(x, False)
        except SystemExit as exit_:
            return None, x, str(exit_)
        return windows, x, ""

    windows, x, died = run(closes={0x503})
    check("a strip that closes between XQueryTree and XFetchName does not end the run", windows is not None, died)
    if windows is not None:
        verdict = smoke.ring.verdict(windows)
        check("... it drops out of the list (3 strips left)", sorted(w["id"] for w in windows) == [0x500, 0x501, 0x502],
              str([hex(w["id"]) for w in windows]))
        check("... so the strip count fails, it does not pass", not verdict[0][0], verdict[0][1])
        check("... and it is not an unexpected X error", x.error_check()[0] and x.gone == {0x503}, x.error_check()[1])
    windows, x, died = run(closes_when_listed={0x502})
    check("a strip that closes as soon as XQueryTree lists it drops out too",
          windows is not None and sorted(w["id"] for w in windows) == [0x500, 0x501, 0x503] and x.error_check()[0],
          died or str(windows))
    windows, x, died = run(closes_after_name={0x501})
    check("a strip that closes after its name is read, before its size, drops out too",
          windows is not None and sorted(w["id"] for w in windows) == [0x500, 0x502, 0x503] and x.error_check()[0],
          died or str(windows))
    windows, x, died = run(stray=True)
    check("any other X error fails the run, with its codes",
          windows is not None and not x.error_check()[0] and "error 11 on GetProperty" in x.error_check()[1],
          died or x.error_check()[1])
    windows, x, died = run()
    check("four strips and no X error pass", windows is not None and len(windows) == 4 and x.error_check()[0]
          and smoke.ring.verdict(windows)[0][0], died)


def main():
    right = [strip(*r) for r in smoke.edges(W, H)]
    check("the strips where ring.rs puts them pass", all(ok for ok, _ in smoke.placed(right, W, H)))
    check("ring.rs's edges on 1920x1080", smoke.edges(W, H) == [(0, 0, 1920, 6), (0, 1074, 1920, 6), (0, 6, 6, 1068),
                                                               (1914, 6, 6, 1068)])
    moved = right[:3] + [strip(1900, 6, 6, 1068)]
    check("a strip off its edge fails", not any(ok for ok, _ in smoke.placed(moved, W, H)))
    short = right[:2] + [strip(0, 6, 6, 500)] + right[3:]
    check("a strip short of its edge's length fails", not any(ok for ok, _ in smoke.placed(short, W, H)))
    check("three strips fail", not any(ok for ok, _ in smoke.placed(right[:3], W, H)))

    xterm = 0x400007
    check("the pointer landing in the window that was there passes",
          all(ok for ok, _ in smoke.through(FakeX(lambda x, y: xterm), [xterm] * 4, W, H)))
    check("the pointer landing in the strip fails",
          not all(ok for ok, _ in smoke.through(FakeX(lambda x, y: 0x600001 if y < 6 else xterm), [xterm] * 4, W, H)))
    check("no window there before the ring fails: landing nowhere is not going through",
          not any(ok for ok, _ in smoke.through(FakeX(lambda x, y: 0), [0] * 4, W, H)))
    check("no window under the pointer with the ring up fails",
          not all(ok for ok, _ in smoke.through(FakeX(lambda x, y: 0), [xterm] * 4, W, H)))
    stuck = FakeX(lambda x, y: xterm, stuck=True)
    stuck.at = (960, 540)
    before = smoke.under_points(stuck, smoke.middles(W, H))
    check("a pointer that never reaches the strips fails, though the same window is under it before and after",
          not any(ok for ok, _ in smoke.through(stuck, before, W, H)))
    late = FakeX(lambda x, y: xterm)
    before = smoke.under_points(late, smoke.middles(W, H))
    late.stuck = True
    check("a pointer that stops moving once the ring shows fails",
          not any(ok for ok, _ in smoke.through(late, before, W, H)))
    fake = FakeX(lambda x, y: xterm)
    fake.at = (5, 5)
    smoke.under_points(fake, smoke.middles(W, H))
    check("the pointer is put back", fake.at == (5, 5))
    vanishing()
    check("a task begun on the idle app that is answered passes", all(ok for ok, _ in begin_results(0)))
    check("a task begun on the idle app with no answer fails, even when it begins once the bar is called up",
          not all(ok for ok, _ in begin_results(1)))
    print(("FAIL  " if failures else "PASS  ") + f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
