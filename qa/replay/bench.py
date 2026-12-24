"""Replay benchmark: watch_and_click's area loop on replayed screens, with an optional recorded voice. NO DESKTOP.

One command, no desktop, no driver, no cloud model, no key. It plays the bridge tests' game board
(``bridge/tests/area_scenes.py``: real pictures as the driver delivers them) through the bridge's own
``WatchAndClick(region=...)``, ``Authorizer`` and ``Arbiter``, on the real clock. A stand-in driver takes the clicks;
the board lights a new cell after each hit, as a game would. The model is a stand-in that finds the lit cell by its
colour (``--think-ms`` adds a fixed delay, for example the local model's measured time), or the local model the app
would load (``--locator app``, needs its weights).

With ``--audio`` (a WAV file) or ``--speech-at`` the run also gets a voice: at the moment speech starts, the bench
sends the arbiter a pause, as the voice detector planned for the duplex work will. That detector is not built: here
speech is found by loudness alone (``onset``, a stand-in), and the time it takes to notice is the stand-in's own,
three 20 ms blocks. What the bench measures is everything after the pause is sent.

Writes, in ``--out`` (default ``qa/replay/results/<time>/``): ``run.jsonl`` (the run log, as the app writes one),
``result.json`` (numbers, bound to the commit, machine and arguments), ``clock.svg``; and prints the clock row.

    bridge/.venv/bin/python qa/replay/bench.py                         # 20 s, stand-in model
    bridge/.venv/bin/python qa/replay/bench.py --seconds 10 --speech-at 6
    bridge/.venv/bin/python qa/replay/bench.py --audio voice.wav --audio-at 5 --think-ms 295
"""

from __future__ import annotations

import argparse
import asyncio
import dataclasses
import json
import math
import platform
import random
import statistics
import subprocess
import sys
import time
import wave
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "bridge"))
sys.path.insert(0, str(HERE))

from openskydive_bridge.arbiter import BUTTON_PRIORITY, VOICE_SOFT, Action, Signal, voice_soft_hold  # noqa: E402
from openskydive_bridge.live_port import LiveEvent  # noqa: E402
from openskydive_bridge.live_voice import LiveVoice, VoiceHands  # noqa: E402
from openskydive_bridge.authorizer import agreed_click  # noqa: E402
from openskydive_bridge.locate_model import Located  # noqa: E402
from openskydive_bridge.run_log import RunLog  # noqa: E402
from openskydive_bridge.watch_area import area_preview, model_view  # noqa: E402
from openskydive_bridge.watch_click import WatchAndClick  # noqa: E402
from tests.area_scenes import AREA, LIT, SIZE, Board, cell_box, cell_centre, render  # noqa: E402
from tests.desk_fakes import StillDesk  # noqa: E402
from tests.test_always_ask import authorizer_for  # noqa: E402

import clock_rows  # noqa: E402

APP = "Board"
CELLS = 16
GLOBAL = {"result": {"receipts": [{"transport": "globalHID", "state": "invoked"}]}}
BLOCK_MS = 20  # the voice is looked at in blocks of this many ms
ONSET_BLOCKS = 3  # loud blocks in a row before it counts as speech (the stand-in detector's own delay)
END_MS = 300  # quiet this long ends a stretch of speech
VOICE_SOURCE = "voice_stand_in"  # how the bench's pause is named to the arbiter and in the run log


# --- the voice -------------------------------------------------------------------------------------------------

def onset(path: Path, threshold_db: float = -35.0) -> list[tuple[float, float]]:
    """The stretches of speech in a WAV file, as (start_ms, end_ms) from its start, by loudness alone.

    A stand-in for a voice detector: a 20 ms block is loud when its RMS is above ``threshold_db`` dBFS; speech starts
    at the first of ``ONSET_BLOCKS`` loud blocks in a row and ends after ``END_MS`` of quiet. 16-bit PCM only."""
    with wave.open(str(path), "rb") as audio:
        if audio.getsampwidth() != 2:
            raise ValueError("only 16-bit PCM WAV files are read")
        rate, channels = audio.getframerate(), audio.getnchannels()
        raw = audio.readframes(audio.getnframes())
    samples = memoryview(raw).cast("h")
    per_block = max(1, rate * BLOCK_MS // 1000) * channels
    floor = 32768.0 * 10 ** (threshold_db / 20)
    loud = []
    for start in range(0, len(samples) - per_block + 1, per_block):
        block = samples[start:start + per_block]
        loud.append(math.sqrt(sum(s * s for s in block) / len(block)) > floor)
    spans, run, begun, quiet = [], 0, None, 0
    for i, is_loud in enumerate(loud):
        if begun is None:
            run = run + 1 if is_loud else 0
            if run >= ONSET_BLOCKS:
                begun, quiet = (i - ONSET_BLOCKS + 1) * BLOCK_MS, 0
        else:
            quiet = 0 if is_loud else quiet + 1
            if quiet * BLOCK_MS >= END_MS:
                spans.append((float(begun), float((i - quiet + 1) * BLOCK_MS)))
                begun, run = None, 0
    if begun is not None:
        spans.append((float(begun), float(len(loud) * BLOCK_MS)))
    return spans


def first_sound_ms(path: Path, level: int = 300) -> float:
    """Where the voice really starts in a WAV file: the first sample above ``level`` (about -40 dBFS). The truth the
    live detector is measured against, so the recording needs quiet before the speech."""
    with wave.open(str(path), "rb") as audio:
        rate, channels = audio.getframerate(), audio.getnchannels()
        samples = memoryview(audio.readframes(audio.getnframes())).cast("h")
    for i, value in enumerate(samples):
        if abs(value) > level:
            return (i // channels) / rate * 1000
    raise ValueError(f"{path}: no sound above {level}")


class SilentModel:
    """The live model, as far as the hands care: it hears the turn and answers after ``reply_ms`` with no intent, so
    the hands go on again. Free and offline: what is measured is the local detector and the hold."""

    name = "silent"

    def __init__(self, reply_ms: float):
        self._reply_ms = reply_ms
        self._on = None

    async def open(self, instructions, tools, on_event):
        self._on = on_event

    async def context(self, summary): pass

    async def speech_start(self): pass

    async def audio(self, pcm): pass

    async def speech_end(self):
        async def reply():
            await asyncio.sleep(self._reply_ms / 1000)
            await self._on(LiveEvent("turn_done"))
        asyncio.ensure_future(reply())

    async def frame(self, jpeg): pass

    async def note(self, text): pass

    async def tool_result(self, call_id, name, result): pass

    async def close(self): pass


# --- the screen: a board that answers clicks ---------------------------------------------------------------------

class Game:
    """The board, rendered afresh for each read; a hit lights another cell (chosen by the seed) at once."""

    def __init__(self, seed: int, log: RunLog):
        self.random = random.Random(seed)
        self.log = log
        self.board = Board(lit=self.random.randrange(CELLS))
        self.shown = self.board
        self.lit_since = time.monotonic()
        self.clicks: list[dict] = []  # {at, hit, reaction_ms}
        self.reads = 0

    async def read(self, app, window=None):
        assert app == APP
        self.reads += 1
        self.shown = self.board
        scene = render(self.board, taken_at=time.monotonic())
        return scene.frame, scene.found

    def click(self, x: float, y: float) -> None:
        now = time.monotonic()
        lit = self.board.lit
        hit = lit is not None and _inside(cell_box(lit), x, y)
        self.clicks.append({"at": now, "hit": hit, "reaction_ms": round((now - self.lit_since) * 1000, 1) if hit else None})
        if hit:
            nxt = self.random.choice([i for i in range(CELLS) if i != lit])
            self.board = dataclasses.replace(self.board, lit=nxt, score=self.board.score + 1)
            self.lit_since = now
            self.log.mark("target", cell=nxt)


def _inside(box, x, y) -> bool:
    return box[0] <= x < box[2] and box[1] <= y < box[3]


class ColourPointer:
    """The stand-in model: points at the cell drawn in the lit colour, in the crop it is handed, as the real one."""

    name = "stand-in"

    def __init__(self, think_ms: float):
        self.think = think_ms / 1000

    def locate(self, image, description):
        if self.think:
            time.sleep(self.think)
        view = model_view(AREA, SIZE)
        rgb = image.convert("RGB")
        for index in range(CELLS):
            x, y = cell_centre(index)
            if rgb.getpixel((x - view[0], y - view[1])) == LIT:
                return Located(x - view[0], y - view[1], 0.9)
        return Located(image.size[0] / 2, image.size[1] / 2, 0.05)


class Hands:
    """Nobody at the desk."""

    def started(self, grace=None): pass

    def acting(self): pass

    def acted(self): pass

    def user_active(self): return False

    def readable(self): return True


def app_locator():
    """The local model the app would load (VAYUN_LOCATE and its weights), or exit saying why not."""
    import os

    from openskydive_bridge.locate_model import Unavailable, choose

    backend = choose(os.environ)
    if isinstance(backend, Unavailable):
        sys.exit(f"--locator app: the local model is not available: {backend}")
    return backend


# --- one run -------------------------------------------------------------------------------------------------

async def run(args, out: Path) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    path = out / "run.jsonl"
    path.write_text("", encoding="utf-8")
    log = RunLog(path)
    log.mark("task_received", query_len=0)
    game = Game(args.seed, log)
    authorizer, arbiter, _ = authorizer_for()
    shown_to = authorizer._run._emit  # noqa: SLF001 - answer the overlay's "hands busy" as the app would

    def emit(event):
        shown_to(event)
        if event.type == "hands" and event.fields["state"] == "busy":
            authorizer._run.hands.ready(event.fields["agreement"], True)  # noqa: SLF001

    authorizer._run._emit = emit  # noqa: SLF001
    sent: list[float] = []

    async def step(name, arguments):
        clicked = agreed_click(arguments["code"])
        assert clicked is not None and clicked[0] == APP
        sent.append(time.monotonic())
        if getattr(args, "deliver", None) is not None:  # voice_click_real.py: the click also goes to a real driver
            cut = await args.deliver(clicked[1], clicked[2], held=authorizer.held)
            if cut is not None:  # the product's path cut it (code_loop.limited): as the toolkit reports a Cut
                authorizer.step_ended("tool_result", GLOBAL)
                return SimpleNamespace(isError=True, content=[{"type": "text", "text": cut}])
        game.click(clicked[1], clicked[2])
        authorizer.step_ended("tool_result", GLOBAL)
        return SimpleNamespace(isError=False, content=[])

    backend = app_locator() if args.locator == "app" else ColourPointer(args.think_ms)
    tool = WatchAndClick(game.read, backend, step, authorizer, watch=Hands(), holds=lambda: authorizer.holds,
                         front=lambda: 1, revoke=authorizer.revoke, preview=area_preview, desk=StillDesk(),
                         hands_busy=authorizer.hands_busy, hands_free=authorizer.hands_free, system="darwin",
                         on_cycle=lambda line: log.mark(clock_rows.CYCLE_EVENT, **line))

    speech = []  # (start_ms, end_ms) on the run's clock
    if args.audio:
        offset = args.audio_at * 1000
        speech = [(offset + a, offset + b) for a, b in onset(args.audio, args.threshold_db)]
    elif args.speech_at is not None:
        speech = [(args.speech_at * 1000, args.speech_at * 1000 + args.speech_ms)]
    started = log.now()
    signal_at: list[float] = []

    async def live():
        """--detector live: the WAV goes to LiveVoice 20 ms at a time, in real time, as a microphone would give it;
        its own detector holds the hands."""
        def soft_hold():
            held = arbiter.signal(voice_soft_hold())
            if held:
                signal_at.append(time.monotonic())
                log.mark("signal", action="pause", source=VOICE_SOFT)
            return held

        hands = VoiceHands(running=lambda: True, status=lambda: "a task is running", pause=lambda: False,
                           resume=lambda: False, stop=asyncio.sleep, steer=lambda text: False, soft_hold=soft_hold,
                           release_soft_hold=arbiter.let_go_of_speaking)
        make = getattr(args, "make_detector", None)  # voice_click_real.py: the bridge's own default_detector()
        voice = LiveVoice(lambda: SilentModel(args.reply_ms), hands, lambda event: None, log.mark,
                          detector=make() if make is not None else None)
        voice.turn_on()
        truth = args.audio_at * 1000 + first_sound_ms(args.audio)
        truth_at.append(started + truth / 1000)  # on time.monotonic, as the clicks
        log.mark("speech", start_ms=round(truth, 1), end_ms=round(truth + 300, 1), source="audio")
        with wave.open(str(args.audio), "rb") as audio:
            if (audio.getframerate(), audio.getsampwidth(), audio.getnchannels()) != (16000, 2, 1):
                raise SystemExit("--detector live reads 16 kHz mono 16-bit WAV files")
            pcm = audio.readframes(audio.getnframes())
        step = 640  # 20 ms
        await asyncio.sleep(max(0.0, args.audio_at - (log.now() - started)))
        t0 = log.now()
        for n, i in enumerate(range(0, len(pcm), step)):
            await voice.listen(pcm[i:i + step])
            await asyncio.sleep(max(0.0, t0 + (n + 1) * 0.02 - log.now()))

    async def voice():
        for start_ms, end_ms in speech:
            log.mark("speech", start_ms=round(start_ms, 1), end_ms=round(end_ms, 1),
                     source="audio" if args.audio else "speech-at")
        if not speech:
            return
        noticed = speech[0][0] + (ONSET_BLOCKS * BLOCK_MS if args.speech_at is None else 0)
        await asyncio.sleep(max(0.0, noticed / 1000 - (log.now() - started)))
        signal_at.append(time.monotonic())
        arbiter.signal(Signal(VOICE_SOURCE, Action.PAUSE, BUTTON_PRIORITY, "You started speaking"))
        log.mark("signal", action="pause", source=VOICE_SOURCE)

    truth_at: list[float] = []
    talking = asyncio.ensure_future(live() if args.detector == "live" else voice())
    began = time.monotonic()
    done = await tool({"app": APP, "target": "the lit cell", "region": list(AREA), "max_clicks": args.max_clicks,
                       "max_seconds": args.seconds})
    ended = time.monotonic()
    talking.cancel()
    log.mark("watch_and_click", clicks=done.clicks, ended=done.ended)
    log.mark("run_ended", result=done.ended)
    return summarize(args, game, done, sent, signal_at, began, ended, path, out, truth_at)


def _pct(values: list[float], q: float) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    return round(ordered[min(len(ordered) - 1, int(q * len(ordered)))], 1)


def summarize(args, game, done, sent, signal_at, began, ended, path: Path, out: Path, truth_at=()) -> dict:
    cycles = done.record.get("cycles", [])
    first = sent[0] if sent else began
    last = sent[-1] if sent else began
    clicking_s = max(last - first, 1e-9)
    reactions = [c["reaction_ms"] for c in game.clicks if c["reaction_ms"] is not None][1:]  # the first: from start
    stages = {}
    for name in ("looked", "checked", "model", "matched", "authorized", "sent", "clicked"):
        values = [c["at"][name] for c in cycles if name in c.get("at", {})]
        if values:
            stages[name] = round(statistics.median(values), 1)
    result = {
        "bench": "qa/replay/bench.py",
        "binding": binding(args),
        "clicks": len(sent),
        "hits": sum(1 for c in game.clicks if c["hit"]),
        "wrong": sum(1 for c in game.clicks if not c["hit"]),
        "clicks_a_minute": round((len(sent) - 1) / clicking_s * 60, 1) if len(sent) > 1 else None,
        "reaction_ms": {"p50": _pct(reactions, 0.5), "p95": _pct(reactions, 0.95), "n": len(reactions)},
        "read_to_click_ms_p50": _pct([c["read_to_click_ms"] for c in cycles if "read_to_click_ms" in c], 0.5),
        "cycle_stage_ms_p50": stages,
        "ended": done.ended,
        "loop_seconds": round(ended - began, 3),
    }
    if signal_at:
        at = signal_at[0]
        after = [t for t in sent if t > at]
        result["voice"] = {
            "pause_sent_s": round(at - began, 3),
            "clicks_sent_after_pause": len(after),
            "last_click_after_pause_ms": round((after[-1] - at) * 1000, 1) if after else 0.0,
            "loop_ended_after_pause_ms": round((ended - at) * 1000, 1),
            "detector": ("live: LiveVoice's speech_detect, 20 ms blocks fed in real time" if args.detector == "live"
                         else "loudness stand-in, 3 x 20 ms blocks" if args.audio else "none (--speech-at: the moment given)"),
        }
        if truth_at:  # the true first sound, on the same clock as the clicks
            onset = truth_at[0]
            late = [t for t in sent if t > onset]
            result["voice"].update({
                "onset_to_hold_ms": round((at - onset) * 1000, 1),
                "onset_to_last_click_ms": round((late[-1] - onset) * 1000, 1) if late else 0.0,
                "onset_to_loop_end_ms": round((ended - onset) * 1000, 1),
                "clicks_after_onset": len(late),
            })
    (out / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    row = clock_rows.row(clock_rows.load(path))
    (out / "clock.svg").write_text(clock_rows.svg(row, f"replay bench, seed {args.seed}"), encoding="utf-8")
    result["_row"] = clock_rows.text(row, width=min(160, max(40, int(row.end_ms / 100) + 2)))
    return result


def binding(args) -> dict:
    def git(*command):
        try:
            return subprocess.run(["git", *command], cwd=ROOT, capture_output=True, text=True, timeout=10).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            return ""

    return {"commit": git("rev-parse", "--short=12", "HEAD"), "dirty": bool(git("status", "--porcelain")),
            "machine": f"{platform.system()} {platform.machine()}", "python": platform.python_version(),
            "locator": args.locator if args.locator == "app" else f"stand-in, think {args.think_ms:g} ms",
            "argv": sys.argv[1:], "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}


def main(argv=None) -> dict:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--seconds", type=float, default=20.0, help="how long the loop may run (its max_seconds)")
    parser.add_argument("--max-clicks", type=int, default=600)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--locator", choices=("stand-in", "app"), default="stand-in")
    parser.add_argument("--think-ms", type=float, default=0.0, help="stand-in model: fixed time per look")
    parser.add_argument("--audio", type=Path, help="a 16-bit PCM WAV file: the voice heard during the run")
    parser.add_argument("--audio-at", type=float, default=0.0, help="seconds into the run the WAV file starts")
    parser.add_argument("--threshold-db", type=float, default=-35.0, help="loudness stand-in's threshold, dBFS")
    parser.add_argument("--speech-at", type=float, help="instead of --audio: speech starts this many seconds in")
    parser.add_argument("--speech-ms", type=float, default=800.0, help="with --speech-at: how long it lasts")
    parser.add_argument("--detector", choices=("stand-in", "live"), default="stand-in",
                        help="live: the WAV goes through LiveVoice's own detector in real time (needs --audio)")
    parser.add_argument("--reply-ms", type=float, default=800.0, help="--detector live: when the silent model answers")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args(argv)
    out = args.out or HERE / "results" / time.strftime("%Y%m%d-%H%M%S")
    result = asyncio.run(run(args, out))
    print(result.pop("_row"))
    print(json.dumps({k: v for k, v in result.items() if k != "binding"}, indent=2))
    print(f"written: {out}")
    return result


if __name__ == "__main__":
    main()
