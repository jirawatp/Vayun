"""Checks the bridge's Windows screen stream (openskydive_bridge.screen_stream) on a Windows machine.

Needs a helper of an older package, named with ``VAYUN_SCREEN_STREAM``: this checkout no longer builds one. None of the parts moves the mouse or presses a key.
Window titles other than the target's are never printed or written (only counts).

* ``--part selftest`` (no desktop needed, works over SSH): the helper's display and window listings (counts), then a
  synthetic stream through the bridge's reader: frames arrive, a newer one is waited for, the helper's times are on
  the reader's clock, close ends the helper.
* ``--part stream --title T`` (reads the desktop): the one on-screen window titled ``T``; a region stream of its place
  with the window tracked, for ``--seconds``. Frames per second, frame age at pick-up from capture and from arrival
  (ms, p50/p95/max), and one frame compared with a GDI grab of the same rectangle (mean absolute difference per
  channel; ~0 means the coordinates agree).
* ``--part follow --title T`` (reads the desktop): prints the tracked window's state and ``window_change`` every
  0.2 s for ``--seconds``, for moving, resizing, minimizing, covering or closing it by hand meanwhile.

Usage: <bridge venv>\\Scripts\\python qa\\live\\click_bench\\screen_stream_win_check.py --part selftest --out f.json
"""

import argparse
import json
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "bridge"))
from openskydive_bridge import screen_stream as ss  # noqa: E402


def pct(values, q):
    if not values:
        return None
    values = sorted(values)
    return round(values[min(len(values) - 1, int(q * len(values)))], 1)


def selftest() -> dict:
    out = {"offered": ss.offered(), "helper": str(ss.helper_path())}
    displays = ss.list_displays()
    windows = ss.list_windows()
    out["displays"] = [{k: d[k] for k in ("x", "y", "width", "height", "main")} for d in displays]
    out["windows_listed"] = len(windows)
    out["windows_with_names"] = sum(1 for w in windows if w.get("names"))
    with ss.ScreenStream(synthetic=(64, 32), fps=120, region=(0.0, 0.0, 64.0, 32.0)) as stream:
        first = stream.wait_newer(0, timeout=5)
        newer = stream.wait_newer(first.seq, timeout=5)
        now = ss.now_ns()
        out["synthetic"] = {
            "first_seq": first.seq, "newer_seq": newer.seq, "size": [newer.width, newer.height],
            "age_ms_from_capture": round((now - newer.capture_ns) / 1e6, 2),
            "times_ordered": newer.capture_ns <= newer.arrival_ns <= newer.publish_ns <= newer.read_ns <= now,
            "info": {k: stream.info.get(k) for k in ("source", "mode", "capture_time")},
        }
        proc = stream._proc
    out["synthetic"]["helper_ended_on_close"] = proc.poll() is not None
    return out


def target(title: str) -> dict:
    found = [w for w in ss.list_windows() if w.get("title") == title and w.get("on_screen") and w.get("layer") == 0]
    if len(found) != 1:
        raise SystemExit(f"{len(found)} on-screen windows titled {title!r}; need exactly one")
    return found[0]


def stream_part(title: str, seconds: float) -> dict:
    window = target(title)
    region = (window["x"], window["y"], window["width"], window["height"])
    out = {"window": {k: window[k] for k in ("x", "y", "width", "height", "app", "names")}}
    from_capture, from_arrival, frames = [], [], 0
    with ss.ScreenStream(region=region, window_id=window["id"]) as stream:
        out["info"] = {k: stream.info.get(k) for k in ("source", "mode", "capture_time", "width", "height")}
        seq, last, started = 0, None, time.monotonic()
        while time.monotonic() - started < seconds:
            frame = stream.wait_newer(seq, timeout=0.5)
            if frame is None:
                continue
            now = ss.now_ns()
            frames += 1
            seq, last = frame.seq, frame
            from_capture.append((now - frame.capture_ns) / 1e6)
            from_arrival.append((now - frame.arrival_ns) / 1e6)
        elapsed = time.monotonic() - started
        out["frames"] = frames
        out["fps"] = round(frames / elapsed, 1)
        out["age_ms_from_capture"] = {"p50": pct(from_capture, 0.5), "p95": pct(from_capture, 0.95),
                                      "max": pct(from_capture, 1.0)}
        out["age_ms_from_arrival"] = {"p50": pct(from_arrival, 0.5), "p95": pct(from_arrival, 0.95)}
        out["window_change"] = stream.window_change()
        if last is not None:
            from PIL import ImageChops, ImageGrab, ImageStat

            grab = ImageGrab.grab(bbox=(region[0], region[1], region[0] + region[2], region[1] + region[3]),
                                  all_screens=True).convert("RGB")
            frame_image = last.image()
            out["frame_size"] = list(frame_image.size)
            out["grab_size"] = list(grab.size)
            if frame_image.size == grab.size:
                out["mean_abs_diff"] = [round(v, 2) for v in ImageStat.Stat(ImageChops.difference(frame_image, grab)).mean]
    return out


def follow(title: str, seconds: float) -> dict:
    window = target(title)
    region = (window["x"], window["y"], window["width"], window["height"])
    seen = []
    with ss.ScreenStream(region=region, window_id=window["id"]) as stream:
        started = time.monotonic()
        while time.monotonic() - started < seconds:
            now = stream.window()
            change = stream.window_change()
            row = {"t": round(time.monotonic() - started, 1), "state": now.state if now else None, "change": change}
            if not seen or (seen[-1]["state"], seen[-1]["change"]) != (row["state"], row["change"]):
                seen.append(row)
                print(json.dumps(row), flush=True)
            time.sleep(0.2)
    return {"transitions": seen}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--part", choices=("selftest", "stream", "follow"), required=True)
    parser.add_argument("--title")
    parser.add_argument("--seconds", type=float, default=10.0)
    parser.add_argument("--out")
    args = parser.parse_args()
    if args.part != "selftest" and not args.title:
        parser.error("--title is needed")
    result = {"part": args.part, "python": sys.version.split()[0]}
    if args.part == "selftest":
        result.update(selftest())
    elif args.part == "stream":
        result.update(stream_part(args.title, args.seconds))
    else:
        result.update(follow(args.title, args.seconds))
    text = json.dumps(result, indent=2, ensure_ascii=False)
    print(text)
    if args.out:
        Path(args.out).write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
