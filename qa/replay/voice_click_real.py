"""Speech onset to the hands really stopping, with the real computer-use driver clicking a real window. USES THE
DESKTOP: the pointer moves and clicks. Run it only when the person has said the desktop may be used.

The loop is bench.py's (the bridge's own WatchAndClick, Authorizer and Arbiter on the replayed board), and each of its
clicks is also sent through the computer-use driver (``ComputerUseDesktop``, as the app's bridge sends it) to a small
window this script opens (``click_target.py``), which writes down when each click reaches it. Each click goes the
product's way: through ``code_loop.limited`` with the run's ``Authorizer.held`` and the driver's reset, as
``real_agent._limited_call`` sends it, so a hold cancels a click in flight and resets the driver's worker. The voice is
a 16 kHz WAV fed to ``LiveVoice.listen`` 20 ms at a time on the real clock, as a capture layer would hand it over, with
the detector the bridge itself uses (``speech_detect.default_detector``; the script stops unless it is the one asked
for with --detector), so the bridge's own speech detector holds the hands. No microphone and no speaker are used.

--noise WAV: the same loop with noise only (say keyboard clicks), to count holds and driver resets a minute.

Measured per trial, on one clock (mach_absolute_time, shared by both processes):
  onset   the first sample of the voice above -40 dBFS, at the moment its 20 ms piece is handed over minus its age
  hold    when the arbiter took the speaking hold
  last    when the last click reached the window (a click already with the driver at the hold still lands)
  leaked  clicks sent to the driver after the hold and before the hold was let go (must be 0), and clicks that reached
          the window in that span later than the in-flight one
Not measured: the microphone, the OS audio buffer and the hand-over from the app to the bridge (no capture layer feeds
LiveVoice yet); see the notes.

    PYTHONPATH=bridge:qa/replay <venv with computer_use_agent and sherpa_onnx>/bin/python qa/replay/voice_click_real.py \
        --audio u8_pad.wav --trials 20 --out DIR            # real driver
    ... --noise clicks.wav --trials 3 --out DIR            # noise alone: holds and resets a minute
    ... --stand-in --click-ms 60                           # no desktop: a sleep stands for the driver
"""

from __future__ import annotations

import argparse
import asyncio
import json
import random
import statistics
import subprocess
import sys
import time
import wave
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bench  # noqa: E402

WINDOW = (200, 200, 480, 360)  # x, y, width, height in screen points: the board's picture, one to one


class ProductPath:
    """A click the product's way (``real_agent._limited_call``): ``code_loop.limited`` with the run's ``held`` and the
    driver's reset. Each call is written down: when sent, when it returned, whether it was cut, and the reset's time."""

    def __init__(self):
        self.calls: list[dict] = []
        self.resets: list[dict] = []

    async def click(self, x: float, y: float, held=None) -> str | None:
        from openskydive_bridge.code_loop import Cut, limited

        code = f"computer.click(at=({WINDOW[0] + x:g}, {WINDOW[1] + y:g}))"
        row = {"sent": time.monotonic()}
        self.calls.append(row)
        outcome = await limited(lambda: self._click(code), code, held, reset=self._timed_reset)
        row["returned"] = time.monotonic()
        if isinstance(outcome, Cut):
            row["cut"] = True
            return outcome.note
        if isinstance(outcome, dict) and outcome.get("isError"):
            raise RuntimeError(json.dumps(outcome)[:400])
        return None

    async def _timed_reset(self):
        row = {"asked": time.monotonic()}
        self.resets.append(row)
        try:
            return await self._reset()
        finally:
            row["done"] = time.monotonic()


class StandInDesktop(ProductPath):
    def __init__(self, click_ms: float, arrived: list[float]):
        super().__init__()
        self._click_ms, self._arrived = click_ms, arrived

    async def _click(self, code: str) -> dict:
        await asyncio.sleep(self._click_ms / 2000)
        self._arrived.append(time.monotonic())
        await asyncio.sleep(self._click_ms / 2000)
        return {}

    async def _reset(self):
        return SimpleNamespace(isError=False)

    async def close(self):
        pass


class RealDesktop(ProductPath):
    def __init__(self):
        super().__init__()
        from openskydive_bridge.real_desktop import ComputerUseDesktop

        self._desktop = ComputerUseDesktop()

    async def _click(self, code: str) -> dict:
        return await self._desktop.call("Click the target", code)

    async def _reset(self):
        return await self._desktop.reset()

    async def close(self):
        await self._desktop.close()


def read_arrivals(path: Path) -> list[float]:
    return [json.loads(line)["t"] for line in path.read_text().splitlines() if line.strip()] if path.exists() else []


def detector_maker(name: str):
    """The detector LiveVoice gets: the bridge's own default (what __main__ passes), checked to be the one asked for."""
    from openskydive_bridge import speech_detect

    made = type(speech_detect.default_detector()).__name__
    if made != name:
        raise SystemExit(f"default_detector() made {made}, not {name}: is sherpa-onnx importable and the Silero model "
                         "at ~/.cache/vayun/voice/silero_vad.onnx?")
    return speech_detect.default_detector, made


def wav_seconds(path: Path) -> float:
    with wave.open(str(path), "rb") as audio:
        return audio.getnframes() / audio.getframerate()


async def trial(n: int, args, desktop, arrived_of, out: Path) -> dict:
    seen = {}
    real_summarize = bench.summarize
    calls_from, resets_from = len(desktop.calls), len(desktop.resets)

    def summarize(a, game, done, sent, signal_at, began, ended, path, o, truth_at=()):
        seen.update(sent=list(sent), signal_at=list(signal_at), truth_at=list(truth_at), began=began, ended=ended,
                    ended_why=done.ended)
        return real_summarize(a, game, done, sent, signal_at, began, ended, path, o, truth_at)

    bench.summarize = summarize
    noise = args.noise is not None
    audio_at = 0.5 if noise else round(random.uniform(1.0, 2.0), 3)
    seconds = audio_at + (wav_seconds(args.noise) if noise else args.after)
    run_args = SimpleNamespace(seconds=seconds, max_clicks=100000, seed=n + 1, locator="stand-in", think_ms=0.0,
                               audio=args.noise if noise else args.audio, audio_at=audio_at, threshold_db=-35.0,
                               speech_at=None, speech_ms=800.0, detector="live", reply_ms=args.reply_ms,
                               out=out / f"t{n:02d}", deliver=desktop.click, make_detector=args.make_detector)
    try:
        await bench.run(run_args, run_args.out)
    finally:
        bench.summarize = real_summarize
    await asyncio.sleep(0.5)  # a click still on its way lands
    arrived = arrived_of()
    calls, resets = desktop.calls[calls_from:], desktop.resets[resets_from:]
    probe_ms = None
    if resets:  # the first click once the driver's worker was reset: what the restart costs the next click
        before = len(arrived_of())
        sent_at = time.monotonic()
        await desktop.click(WINDOW[2] / 2, WINDOW[3] / 2)
        await asyncio.sleep(0.3)
        landed = arrived_of()[before:]
        probe_ms = round((landed[0] - sent_at) * 1000, 1) if landed else None
        desktop.calls.pop()
    cuts = [c for c in calls if c.get("cut")]
    reset_ms = [round((r["done"] - r["asked"]) * 1000, 1) for r in resets if "done" in r]
    landed_ms = [round((t - c["sent"]) * 1000, 1) for c in calls if not c.get("cut")
                 for t in [min((a for a in arrived if a >= c["sent"]), default=None)] if t is not None]
    common = {"trial": n, "ended": seen["ended_why"], "clicks_sent": len(calls), "cuts": len(cuts),
              "resets": len(resets), "reset_ms": reset_ms, "click_after_reset_ms": probe_ms,
              "click_ms_median": statistics.median(landed_ms) if landed_ms else None,
              # a click that failed without being cut, or the driver timing out: stuck, not paused
              "stuck": seen["ended_why"] == "driver_timeout" or (seen["ended_why"] == "click_failed" and not cuts)}
    if noise:
        minutes = max(1e-9, (seen["ended"] - seen["began"]) / 60)
        return {**common, "noise_s": round(seen["ended"] - seen["began"], 2), "holds": len(seen["signal_at"]),
                "holds_per_min": round(len(seen["signal_at"]) / minutes, 1),
                "resets_per_min": round(len(resets) / minutes, 1)}
    onset, hold = seen["truth_at"][0], seen["signal_at"][0] if seen["signal_at"] else None
    if hold is None:
        return {**common, "error": "no hold"}
    release = hold + args.reply_ms / 1000  # the silent model answers then and the speaking hold is let go
    window = [t for t in arrived if seen["began"] <= t < release]
    last = max(window, default=None)
    in_flight = [c for c in calls if c["sent"] <= hold < c.get("returned", float("inf"))]
    landed_after_hold = [t for t in window if t > hold]
    return {
        **common, "audio_at_s": audio_at,
        "onset_to_hold_ms": round((hold - onset) * 1000, 1),
        "onset_to_last_click_ms": round((last - onset) * 1000, 1) if last is not None else None,
        "in_flight_at_hold": len(in_flight),
        "in_flight_cut": len([c for c in in_flight if c.get("cut")]),
        "hold_to_cut_returned_ms": [round((c["returned"] - hold) * 1000, 1) for c in in_flight if c.get("cut")],
        "sent_after_hold": len([c for c in calls if hold < c["sent"] < release]),
        "landed_after_hold": len(landed_after_hold),
        "leaked": len([c for c in calls if hold < c["sent"] < release]) + max(0, len(landed_after_hold) - len(in_flight)),
        "raw": {"onset": onset, "hold": hold, "calls": calls, "resets": resets, "arrived": window},
    }


def stats(values: list[float]) -> dict | None:
    return {"median": statistics.median(values), "max": max(values), "min": min(values), "n": len(values)} if values else None


async def main_async(args) -> int:
    args.out.mkdir(parents=True, exist_ok=True)
    args.make_detector, detector = detector_maker(args.detector)
    arrivals_path = args.out / "arrivals.jsonl"
    target = None
    stand_in_arrived: list[float] = []
    if args.stand_in:
        desktop = StandInDesktop(args.click_ms, stand_in_arrived)
        arrived_of = lambda: list(stand_in_arrived)  # noqa: E731
    else:
        arrivals_path.write_text("")
        target = subprocess.Popen([sys.executable, "-I", str(HERE / "click_target.py"), str(arrivals_path), *map(str, WINDOW)])
        await asyncio.sleep(2.0)
        desktop = RealDesktop()
        arrived_of = lambda: read_arrivals(arrivals_path)  # noqa: E731
    rows = []
    try:
        for n in range(args.trials):
            row = await trial(n, args, desktop, arrived_of, args.out)
            rows.append(row)
            print(json.dumps({k: v for k, v in row.items() if k != "raw"}), flush=True)
    finally:
        await desktop.close()
        if target is not None:
            target.terminate()
    ok = [r for r in rows if "error" not in r]
    summary = {"trials": len(rows), "ok": len(ok), "driver": "stand-in" if args.stand_in else "computer-use",
               "detector": detector, "path": "code_loop.limited + Authorizer.held + driver reset",
               "audio": str(args.noise or args.audio), "reply_ms": args.reply_ms,
               "clicks_sent_total": sum(r["clicks_sent"] for r in ok), "cuts_total": sum(r["cuts"] for r in ok),
               "resets_total": sum(r["resets"] for r in ok),
               "reset_ms": stats([m for r in ok for m in r["reset_ms"]]),
               "click_after_reset_ms": stats([r["click_after_reset_ms"] for r in ok if r["click_after_reset_ms"] is not None]),
               "click_ms_median": stats([r["click_ms_median"] for r in ok if r["click_ms_median"] is not None]),
               "stuck": len([r for r in rows if r["stuck"]])}
    if args.noise:
        summary.update(holds_total=sum(r["holds"] for r in ok), holds_per_min=stats([r["holds_per_min"] for r in ok]),
                       resets_per_min=stats([r["resets_per_min"] for r in ok]))
    else:
        holds = [r["onset_to_hold_ms"] for r in ok]
        stopped = [max(r["onset_to_hold_ms"], r["onset_to_last_click_ms"] or 0) for r in ok]
        summary.update(
            onset_to_hold_ms=stats(holds), onset_to_hands_stopped_ms=stats(stopped),
            in_flight_at_hold=sum(r["in_flight_at_hold"] for r in ok), in_flight_cut=sum(r["in_flight_cut"] for r in ok),
            hold_to_cut_returned_ms=stats([m for r in ok for m in r["hold_to_cut_returned_ms"]]),
            leaked_total=sum(r["leaked"] for r in ok), sent_after_hold_total=sum(r["sent_after_hold"] for r in ok))
    (args.out / "summary.json").write_text(json.dumps({"summary": summary, "trials": rows}, indent=1))
    print(json.dumps(summary, indent=1))
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    voice = ap.add_mutually_exclusive_group(required=True)
    voice.add_argument("--audio", type=Path, help="16 kHz mono WAV: quiet, then speech")
    voice.add_argument("--noise", type=Path, help="16 kHz mono WAV of noise alone: holds and resets a minute")
    ap.add_argument("--detector", default="SileroDetector", help="the class default_detector() must make")
    ap.add_argument("--trials", type=int, default=20)
    ap.add_argument("--after", type=float, default=2.5, help="seconds the loop runs after the voice starts")
    ap.add_argument("--reply-ms", type=float, default=1500.0, help="when the silent model answers and the hold goes")
    ap.add_argument("--stand-in", action="store_true", help="no desktop: a sleep stands for the driver")
    ap.add_argument("--click-ms", type=float, default=60.0)
    ap.add_argument("--out", type=Path, required=True)
    return asyncio.run(main_async(ap.parse_args()))


if __name__ == "__main__":
    raise SystemExit(main())
