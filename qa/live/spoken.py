"""Spoken tasks through the bridge and cloud voice, each judged from the desktop, with a profile of where its time went.

    bridge/.venv/bin/python qa/live/spoken.py --out DIR [--tasks sum,browse] [--runs 1] [--browser APP]
    bridge/.venv/bin/python qa/live/spoken.py --out DIR --bridge-root ../a-checkout-of-main

The sentences are said by macOS ``say`` and sent as microphone frames, so the room stays silent. The bridge may use
only the test's own apps (locked_bridge.py). Keep your hands off: a run that you touch is marked invalid.
"""

import argparse
import datetime as dt
import json
import os
import queue
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import closing, contextmanager, suppress
from pathlib import Path

import run_profile
from bridge_task import ENDINGS, belongs, calc_display, calc_tree
from form_page import DryPage
from speech import recording, speak
from spoken_tasks import CALCULATOR, DICTIONARY, QUIET_S, SENTENCES, Seen, Sentence, judge
from trains_page import TrainsPage

HERE = Path(__file__).resolve().parent
READY_S, LIMIT_S = 60.0, 100.0
STOP_S, CLOSE_S = 20.0, 5.0  # how long a stopped task and a closed app may take to end
LATE_S = 3.0  # how long after a task's end a change said while it ran may still come
ASKED = "asked"  # this runner's own event: the overlay's part sent a request
VOICE_PAUSES = ("Holding…", "Paused by voice")  # the person speaking, not somebody's hands (arbiter.py)
UI = ["confirm_picture"]  # as the overlay (src/core/protocol.ts, OVERLAY_UI)
BROWSER = "Google Chrome for Testing"


def overlay_reply(ev: dict, task: str, events: list[dict]) -> dict | None:
    """What the overlay sends back for a voice event; a question is answered no, since no sentence needs one."""
    match ev:
        case {"type": "voice_request", "submit": True, "text": str(text)} if text.strip() and not running(events):
            early = {"early": True} if ev.get("early") is True else {}
            if asked(events):
                return {"type": "follow_up", "task": task, "text": text.strip(), "ui": UI, **early}
            return {"type": "start", "task": task, "text": text.strip(), "mode": "act", "ui": UI, **early}
        case {"type": "voice_steer", "task": str(steered), "text": str(text)}:
            return {"type": "follow_up", "task": steered, "text": text, "steer": True, "ui": UI}
        case {"type": "confirm", "id": str(question)}:
            return {"type": "answer", "task": task, "id": question, "allow": False}
    return None


def asked(events: list[dict]) -> bool:
    return any(e["ev"].get("type") == ASKED for e in events)


def ending(events: list[dict]) -> str:
    """How the last request ended; none while it runs, or when there was none."""
    last = next((e["ev"]["type"] for e in reversed(events) if e["ev"].get("type") in (*ENDINGS, "timeout", ASKED)), ASKED)
    return "none" if last == ASKED else last


def running(events: list[dict]) -> bool:
    return asked(events) and ending(events) == "none"


def over(task: Sentence, events: list[dict], said: float, now: float) -> bool:
    """Whether the run is finished; ``said`` is when the sentence ended."""
    if task.quiet:
        return now - said >= QUIET_S
    if ending(events) == "none":
        return now - said >= LIMIT_S
    ended = max(e["t"] for e in events if e["ev"].get("type") in ENDINGS)
    return now - max(said, ended) >= LATE_S


def touched(events: list[dict]) -> str:
    """Why the run does not count: somebody used the mouse or the keyboard."""
    return next((str(e["ev"].get("reason")) for e in events
                 if e["ev"].get("type") == "paused" and e["ev"].get("reason") not in VOICE_PAUSES), "")


class VoiceBridge:
    """One bridge process with cloud voice on, and the overlay's part in front of it."""

    def __init__(self, root: Path, logs: Path, apps: tuple[str, ...]) -> None:
        self.stderr = (logs / "bridge.stderr.log").open("w")
        env = {**os.environ, "VAYUN_AGENT": "jiuwen", "VAYUN_RUN_LOGS": str(logs),
               "PYTHONPATH": str(root / "bridge")}
        self.process = subprocess.Popen([sys.executable, str(HERE / "locked_bridge.py"), *apps], text=True, env=env,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr)
        self.events: queue.Queue[tuple[float, dict]] = queue.Queue()
        self.writing = threading.Lock()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        for line in self.process.stdout or ():
            self.events.put((time.time(), json.loads(line)))

    def send(self, command: dict) -> None:
        with self.writing:
            assert self.process.stdin is not None
            self.process.stdin.write(json.dumps({"dir": "command", **command}) + "\n")
            self.process.stdin.flush()

    def take(self, seconds: float) -> tuple[float, dict] | None:
        try:
            return self.events.get(timeout=seconds)
        except queue.Empty:
            if self.process.poll() is not None:
                raise SystemExit("The bridge exited; see bridge.stderr.log") from None
            return None

    def voice_on(self) -> None:
        self.send({"type": "set_live_voice", "on": True, "voice_provider": "gemini"})
        until = time.time() + READY_S
        while time.time() < until:
            match self.take(0.1):
                case (_, {"type": "voice_ready"}):
                    return
                case (_, {"type": "live_voice", "on": False, "reason": str(reason)}) if reason:
                    raise SystemExit(f"Cloud voice is not available: {reason}")
        raise SystemExit("Cloud voice did not become ready")

    def close(self) -> None:
        self.process.kill()
        self.process.wait()
        self.stderr.close()


def listen(bridge: VoiceBridge, task: Sentence, tag: str, pcm: bytes, events: list[dict]) -> tuple[float, float]:
    """Adds the run's events to ``events``; returns when the sentence began and ended."""
    said: list[tuple[float, float]] = []
    speaking = threading.Thread(target=lambda: said.append(speak(pcm, bridge.send, time.time, time.sleep)))
    speaking.start()
    while not said or not over(task, events, said[0][1], time.time()):
        if (got := bridge.take(0.05)) is None:
            continue
        at, ev = got
        if not belongs(ev, tag):
            continue
        reply = overlay_reply(ev, tag, events)
        events.append({"t": at, "ev": {k: v for k, v in ev.items() if k not in ("preview", "pcm")}})
        if reply is not None:
            bridge.send(reply)
            if ev["type"] == "voice_request":
                events.append({"t": time.time(), "ev": {"type": ASKED, "early": "early" in reply}})
        if touched(events):
            break
    speaking.join()
    if ending(events) == "none" and not task.quiet:
        events.append({"t": time.time(), "ev": {"type": "timeout"}})
    stop(bridge, tag, events)
    return said[0]


def stop(bridge: VoiceBridge, tag: str, events: list[dict]) -> None:
    """Ends a task that has not ended, and waits for it: the next run needs the bridge to itself."""
    bridge.send({"type": "stop", "task": tag})
    if not asked(events) or ending(events) in ENDINGS:
        return
    until = time.time() + STOP_S
    while time.time() < until:
        match bridge.take(0.1):
            case (_, {"type": str(kind), "task": str(task)}) if kind in ENDINGS and task == tag:
                return
    raise SystemExit(f"{tag} did not stop")


def pids(app: str) -> set[int]:
    program = rf"/{app}\.app/Contents/MacOS/{app}( |$)"
    found = subprocess.run(["/usr/bin/pgrep", "-f", program], capture_output=True, text=True, check=False)
    return {int(pid) for pid in found.stdout.split()}


@contextmanager
def closed_apps(apps: tuple[str, ...]) -> Iterator[None]:
    """A run starts with the test apps closed, and closes them at its end."""
    if already := [app for app in apps if pids(app)]:
        raise SystemExit(f"Close {', '.join(already)} first: a run starts with it closed")
    try:
        yield
    finally:
        for pid in (pid for app in apps for pid in pids(app)):
            with suppress(ProcessLookupError):  # it closed by itself
                os.kill(pid, signal.SIGTERM)
        until = time.time() + CLOSE_S
        while any(pids(app) for app in apps) and time.time() < until:
            time.sleep(0.1)


def test_browser(browser: Path | None) -> Path:
    if browser is None or browser.stem != BROWSER:
        raise SystemExit(f"The sentences about a page need --browser with the path of {BROWSER}.app")
    return browser


@contextmanager
def test_page(task: Sentence, browser: Path | None) -> Iterator[DryPage | None]:
    if not task.page:
        yield None
        return
    browser = test_browser(browser)
    if pids(BROWSER):
        raise SystemExit(f"Close {BROWSER} first: the agent could act in its open window")
    page = (TrainsPage(dt.date.today()) if task.page == "trains" else DryPage()).start()
    with tempfile.TemporaryDirectory(prefix="spoken-page-", ignore_cleanup_errors=True) as profile:
        window = subprocess.Popen([str(browser / "Contents/MacOS" / BROWSER), f"--user-data-dir={profile}",
                                   f"--app={page.url}", "--window-position=80,60", "--window-size=1100,900",
                                   "--no-first-run", "--no-default-browser-check", "--lang=en-US"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            time.sleep(4.0)
            yield page
        finally:
            window.terminate()
            window.wait(timeout=10)
            page.close()


def without_dropped(events: list[dict]) -> list[dict]:
    """The events without the requests that began on a sentence's first words and were stopped before the whole of it was
    passed on: the voice model decided that they were no requests."""
    kinds = [str(e["ev"].get("type")) for e in events]
    dropped: set[int] = set()
    for start, event in enumerate(events):
        if kinds[start] != ASKED or not event["ev"].get("early"):
            continue
        end = next((n for n in range(start + 1, len(events)) if kinds[n] in ("stopped", "voice_steer", ASKED)), None)
        if end is not None and kinds[end] == "stopped":
            dropped.update(range(start, end + 1))
    return [event for n, event in enumerate(events) if n not in dropped]


def passed_on(events: list[dict]) -> tuple[str, ...]:
    return tuple(str(e["ev"].get("text")) for e in events if e["ev"].get("type") == "voice_steer"
                 or (e["ev"].get("type") == "voice_request" and e["ev"].get("submit") and not e["ev"].get("early")))


def look(task: Sentence, page: DryPage | None, events: list[dict]) -> Seen:
    """The desktop at the end of a run, before its apps are closed."""
    opened = tuple(app for app in (CALCULATOR, DICTIONARY) if pids(app))
    display = (calc_display(calc_tree()) or "") if task.result and CALCULATOR in opened else ""
    whole = any(e["ev"].get("type") == ASKED and not e["ev"].get("early") for e in events)
    return Seen(opened=opened, display=display, page=dict(page.state) if page else {}, started=whole,
                ending=ending(without_dropped(events)), passed_on=passed_on(events))


def run_once(bridge: VoiceBridge, name: str, n: int, pcm: bytes, page: DryPage | None, out: Path) -> dict:
    task, logs = SENTENCES[name], out / "logs" / name
    known, base = set(logs.glob("*.jsonl")), out / f"{name}-{n}"
    with closed_apps((CALCULATOR, DICTIONARY)):
        events: list[dict] = []
        try:
            began, ended = listen(bridge, task, f"{name}-{n}", pcm, events)
        finally:
            told = [e for e in events if e["ev"].get("type") not in ("voice_audio", "voice_level")]
            base.with_suffix(".events.jsonl").write_text("".join(json.dumps(e) + "\n" for e in told), encoding="utf-8")
        seen = look(task, page, events)
    verdict, why_invalid = judge(task, seen), touched(events)
    finish = [e for e in told if e["ev"].get("type") in ENDINGS]
    upto = told[:told.index(finish[-1]) + 1] if ending(told) in ENDINGS else told
    run = run_profile.profile(name, upto, run_profile.read_logs(logs, known), ended, ended - began)
    base.with_suffix(".profile.svg").write_text(run_profile.svg(run), encoding="utf-8")
    return {"task": name, "run": n, "valid": not why_invalid, "invalid_because": why_invalid, **verdict.model_dump(),
            **run_profile.totals(run), "seen": seen.model_dump()}


def run(name: str, runs: int, root: Path, browser: Path | None, voice: str, out: Path) -> Iterator[dict]:
    task, logs = SENTENCES[name], out / "logs" / name
    logs.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="spoken-") as scratch:
        pcm = recording(task.words, voice, Path(scratch))
    apps = (BROWSER,) if task.page else (CALCULATOR, DICTIONARY)
    with closing(VoiceBridge(root, logs, apps)) as bridge:
        bridge.voice_on()
        for n in range(runs):
            with test_page(task, browser) as page:
                yield run_once(bridge, name, n, pcm, page, out)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tasks", default=",".join(SENTENCES))
    parser.add_argument("--runs", type=int, default=1, help="runs of each sentence in one bridge; the first is cold")
    parser.add_argument("--bridge-root", type=Path, default=HERE.parents[1], help="the checkout whose bridge runs")
    parser.add_argument("--browser", type=Path, help=f"path of {BROWSER}.app, for the sentences about a page")
    parser.add_argument("--voice", default="Samantha", help="the macOS voice that says the sentences")
    args = parser.parse_args()
    names = args.tasks.split(",")
    if unknown := set(names) - set(SENTENCES):
        raise SystemExit(f"Unknown sentences: {', '.join(sorted(unknown))}")
    if any(SENTENCES[name].page for name in names):
        test_browser(args.browser)
    args.out.mkdir(parents=True)
    commit = subprocess.check_output(["git", "-C", str(args.bridge_root), "rev-parse", "HEAD"], text=True).strip()
    with (args.out / "runs.jsonl").open("w", encoding="utf-8") as results:
        for name in names:
            for result in run(name, args.runs, args.bridge_root.resolve(), args.browser, args.voice, args.out):
                print(json.dumps({"commit": commit, **result}, ensure_ascii=False), file=results, flush=True)
                print(name, "ok" if result["ok"] else f"failed: {result['why']}", f"{result['ended_s']:.1f} s", flush=True)
    print(run_profile.page(args.out))


if __name__ == "__main__":
    main()
