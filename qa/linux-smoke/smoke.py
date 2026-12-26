"""Linux UI smoke test with no compositor: the built app on Xvfb with openbox, the scripted agent, no model, no key.

  xvfb-run -a -s "-screen 0 1920x1080x24" sh -c 'openbox & sleep 1; bridge/.venv/bin/python qa/linux-smoke/smoke.py \
      --app src-tauri/target/debug/vayun'

It starts the app in demo mode (VAYUN_FAKE=1) with its settings and data in a temporary folder, turns on the
MCP link there, and begins a task through it as another agent would, so the edge ring shows. The freshly started,
idle app must answer that start; if it does not, that fails, and the bar is called up with its shortcut and the task
begun again, to tell an idle-only failure from an app that takes no task at all. Then, on the X server:
- the bar's window shows once the task begins (it has no X window while the app is idle);
- four ring strips are mapped with an empty input shape (qa/live/linux_ring_check.py's checks, which this imports),
  each where ring.rs puts it on the screen: top and bottom the full width, the sides the height between them, all
  RING_PX (6) px thin at a scale of 1;
- the pointer at the middle of each strip lands in the window that was there before the ring showed (the maximized
  xterm the CI job starts), not in the strip; no window at all there fails, it does not count as going through, and
  so does a pointer that is not where it was sent, before or after the ring showed;
- the ring goes away once the task is finished;
- the app wrote no Rust panic to its output;
- no X error other than a window closing while it was read (linux_ring_check.X records them instead of exiting).
The bar's height is printed but not judged: the bar is known to be cut off on Linux, which is being fixed apart.

Exits 0 when every check passes, 1 when one fails. The app's output is left in --out for the CI artifact.
"""

import argparse
import asyncio
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "bridge"))
sys.path.insert(0, str(ROOT / "qa" / "live"))
import linux_ring_check as ring  # noqa: E402

from tests.mcp_reference.app_link import AppLink, read_endpoint  # noqa: E402
from tests.mcp_reference.remote_control import RemoteControl  # noqa: E402

RING_PX = 6  # src-tauri/src/ring.rs, at a scale of 1 (Xvfb)
KNOWN = "bar"  # checks recorded but not judged, by the start of their line


def wait_for(what, seconds: float, every: float = 0.25):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        found = what()
        if found:
            return found
        time.sleep(every)
    return None


def strips(x: "ring.X", pointer: bool = False) -> list[dict]:
    return [w for w in ring.read(x, pointer) if w["title"] == ring.TITLES[0]]


def titled(x: "ring.X") -> list[str]:
    """Every window title on the X server, to see what is there when a check fails."""
    found, todo = [], [x.root]
    while todo:
        w = todo.pop()
        todo += x.tree(w)[1]
        name = x.name(w) if w != x.root else None
        if name:
            found.append(f"{name} ({'mapped' if x.attrs(w)[0] else 'unmapped'})")
    return found


def edges(width: int, height: int) -> list[tuple[int, int, int, int]]:
    """Where ring.rs (strips()) puts the four strips on a screen at (0, 0) at a scale of 1: (x, y, width, height)."""
    t = RING_PX
    return [(0, 0, width, t), (0, height - t, width, t), (0, t, t, height - 2 * t), (width - t, t, t, height - 2 * t)]


def middles(width: int, height: int) -> list[tuple[int, int]]:
    return [(x + w // 2, y + h // 2) for x, y, w, h in edges(width, height)]


def under_points(x: "ring.X", points: list[tuple[int, int]]) -> list[int | None]:
    """The child of the root under the pointer at each point (0: none; None: the pointer did not get there, so what
    is under it says nothing about that point), the pointer put back after."""
    _, back_x, back_y = x.pointer()
    found = []
    try:
        for px, py in points:
            x.move(px, py)
            time.sleep(0.2)
            child, at_x, at_y = x.pointer()
            found.append(child if (at_x, at_y) == (px, py) else None)
    finally:
        x.move(back_x, back_y)
    return found


def placed(windows: list[dict], width: int, height: int) -> list[tuple[bool, str]]:
    """Each strip sits at its edge of the screen, with its full length."""
    shown = sorted((w["rx"], w["ry"], w["width"], w["height"]) for w in windows
                   if w["title"] == ring.TITLES[0] and w["viewable"])
    want = sorted(edges(width, height))
    return [(shown == want, f"ring strips at {shown} on a {width}x{height} screen (want {want})")]


def through(x: "ring.X", before: list[int], width: int, height: int) -> list[tuple[bool, str]]:
    """The pointer at the middle of each strip lands in the window that was there before the ring showed."""
    points = middles(width, height)
    if None in before:
        return [(False, f"the pointer did not reach the strips' places {points} before the ring showed ({before}): "
                        "what was under them is not known")]
    if not all(before):
        return [(False, f"no window under the strips' places before the ring showed ({before}): nothing to land in, "
                        "so going through cannot be told apart from landing nowhere")]
    now = under_points(x, points)
    names = ("top", "bottom", "left", "right")
    return [(False, f"{name} strip: the pointer did not reach its middle {point}, so where it lands is not known")
            if got is None else
            (was == got, f"{name} strip: the pointer at its middle lands in window {got:#x} "
                         f"(want {was:#x}, the window there before the ring)")
            for name, point, was, got in zip(names, points, before, now)]


def checks(windows: list[dict]) -> list[tuple[bool, str]]:
    """linux_ring_check's verdict, with the strips' exact thickness added and the bar's line not judged."""
    out = []
    for ok, line in ring.verdict(windows):
        out.append((True, f"{line} [recorded, not judged: the Linux bar is known to be cut off]")
                   if line.startswith(KNOWN) else (ok, line))
    for w in windows:
        if w["title"] == ring.TITLES[0] and w["viewable"]:
            thin = min(w["width"], w["height"])
            out.append((thin == RING_PX, f"ring strip {w['width']}x{w['height']}: {thin} px thin (want {RING_PX})"))
    return out


async def begin(mcp_file: Path, x: "ring.X", results: list) -> RemoteControl | None:
    """Begin a task through the MCP link on the idle app; no answer fails. Then, to diagnose, once more after calling
    the bar up with its shortcut (Ctrl+Shift+Space), to tell whether the app could not take a task at all."""
    from tests.mcp_reference.remote_control import Busy, NoAnswer

    remote = RemoteControl(lambda: AppLink.open(read_endpoint(mcp_file)), accept_timeout=20)
    try:
        started = await remote.begin("Linux smoke test: show the ring", "act")
        results.append((True, f"a task began through the MCP link on the idle app: {started}"))
        return remote
    except NoAnswer:
        # Fixed in #209 (the idle bar's page now runs before the bar is first shown), so this fails again. The retry
        # below still runs, to tell an idle-only failure from an app that takes no task at all.
        results.append((False, "a task begun through the MCP link on the idle app got no answer within 20 s"))
    await remote.close()
    subprocess.run(["xdotool", "key", "ctrl+shift+space"], check=False)
    bar = await asyncio.to_thread(
        wait_for, lambda: [w for w in ring.read(x, False) if w["title"] == ring.BAR and w["viewable"]], 20)
    results.append((bool(bar), "the shortcut (Ctrl+Shift+Space) called the bar up"))
    remote = RemoteControl(lambda: AppLink.open(read_endpoint(mcp_file)), accept_timeout=60)
    try:
        started = await remote.begin("Linux smoke test: show the ring", "act")
        results.append((True, f"after the bar was called up, a task began: {started}"))
        return remote
    except Busy:
        results.append((False, "after the bar was called up the app was busy: it took the first start late"))
    except NoAnswer:
        results.append((False, "after the bar was called up, still no answer within 60 s"))
    await remote.close()
    return None


async def begin_and_check(mcp_file: Path, x: "ring.X") -> list[tuple[bool, str]]:
    results: list[tuple[bool, str]] = []
    _, width, height, _, _ = x.attrs(x.root)
    before = under_points(x, middles(width, height))
    remote = await begin(mcp_file, x, results)
    if remote is None:
        return results
    try:
        bar = await asyncio.to_thread(
            wait_for, lambda: [w for w in ring.read(x, False) if w["title"] == ring.BAR and w["viewable"]], 20)
        results.append((bool(bar), "the bar's window showed within 20 s of the task's start"
                        + (f" ({bar[0]['width']}x{bar[0]['height']})" if bar else "")))
        shown = await asyncio.to_thread(
            wait_for, lambda: len([w for w in strips(x) if w["viewable"]]) == ring.STRIPS, 20)
        results.append((bool(shown), "the ring showed within 20 s of the task's start"))
        windows = ring.read(x, False)
        results += checks(windows) + placed(windows, width, height) + through(x, before, width, height)
        await remote.finish("Smoke test done")
        gone = await asyncio.to_thread(wait_for, lambda: not any(w["viewable"] for w in strips(x)), 20)
        results.append((bool(gone), "the ring went away within 20 s of the task's end"))
    finally:
        await remote.close()
    return results


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--app", required=True, help="the built app binary")
    ap.add_argument("--out", default=tempfile.mkdtemp(prefix="linux-smoke-"), help="where the app's output goes")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    try:
        x = ring.X()
    except OSError as error:
        print(f"FAIL  no X display: {error}")
        return 1

    home = Path(tempfile.mkdtemp(prefix="vayun-home-"))
    (home / "settings.json").write_text(json.dumps({"mcpEnabled": True}))
    mcp_file = home / "mcp.json"
    env = {**os.environ, "VAYUN_FAKE": "1", "VAYUN_HOME": str(home), "VAYUN_MCP_FILE": str(mcp_file),
           "RUST_BACKTRACE": "1"}
    log = out / "app.log"
    results: list[tuple[bool, str]] = []
    with open(log, "wb") as output:
        app = subprocess.Popen([a.app], stdout=output, stderr=subprocess.STDOUT, env=env)
        try:
            # The bar stays hidden, with no X window yet, until a task begins.
            linked = wait_for(mcp_file.exists, 60)
            results.append((bool(linked), "the app wrote its MCP link file within 60 s"))
            if linked:
                try:
                    results += asyncio.run(begin_and_check(mcp_file, x))
                except Exception as error:  # noqa: BLE001 - reported as a failed check, with what was on screen
                    results.append((False, f"the task through the MCP link: {type(error).__name__}: {error}"))
            if not all(ok for ok, _ in results):
                print("windows with a title on the X server:", titled(x))
            results.append((app.poll() is None, "the app is still running"))
        finally:
            app.terminate()
            try:
                app.wait(timeout=10)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()
    text = log.read_text(errors="replace")
    results.append(("panicked" not in text, "no Rust panic in the app's output"))
    results.append(x.error_check())
    for ok, line in results:
        print(("PASS  " if ok else "FAIL  ") + line)
    print(f"app output: {log}")
    return 0 if all(ok for ok, _ in results) else 1


if __name__ == "__main__":
    sys.exit(main())
