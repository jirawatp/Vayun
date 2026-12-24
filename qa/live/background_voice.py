"""The Background test's spoken case: the sentence goes as microphone frames to cloud voice, and with Streaming one Gemini
Live session both hears it and acts. macOS says the sentence (``say``), so the room stays silent. Needs GEMINI_API_KEY."""
import json
import os
import tempfile
import threading
import time
from collections.abc import Iterator
from contextlib import closing
from pathlib import Path

from openskydive_bridge.confirmation import TAKE_OVER_ALLOW
from speech import recording, speak
from spoken import ENDINGS, VOICE_PAUSES, VoiceBridge

SENTENCE = "On the planner test page, type the name Ada, pick Banana, light the star, then submit the form."
STREAMING = {"VAYUN_BRAIN": "gemini-live"}  # as Settings, Models, How tasks run, Streaming
ROOT = Path(__file__).resolve().parents[2]


def as_overlay(event: dict, task: str, asked: bool) -> dict | None:
    """What the overlay in Background mode answers to an event of the bridge (src/ui/controller.ts), or None. A question
    to take over the mouse and keyboard is answered Skip, any other Allow."""
    match event:
        case {"type": "voice_request", "submit": True, "text": str(text)} if text.strip():
            early = {"early": True} if event.get("early") is True else {}
            how = {"type": "follow_up"} if asked else {"type": "start", "mode": "act", "background": True}
            return {**how, "task": task, "text": text.strip(), "ui": ["confirm_picture"], **early}
        case {"type": "voice_steer", "task": str(steered), "text": str(text)}:
            return {"type": "follow_up", "task": steered, "text": text, "steer": True, "ui": ["confirm_picture"]}
        case {"type": "confirm", "id": str(question)}:
            return {"type": "answer", "task": task, "id": question, "allow": event.get("allow") != TAKE_OVER_ALLOW}
    return None


def heard(bridge: VoiceBridge, timeout: float, log_file: Path) -> Iterator[dict]:
    """The bridge's events until the time is up, sound left out, each written to the log without its picture."""
    deadline = time.monotonic() + timeout
    with log_file.open("w", encoding="utf-8") as log:
        while time.monotonic() < deadline:
            if (got := bridge.take(0.1)) is None or got[1].get("type") in ("voice_audio", "voice_level"):
                continue
            kept = {key: value for key, value in got[1].items() if key != "preview"}
            log.write(json.dumps({"t": got[0], **kept}, ensure_ascii=False) + "\n")
            yield got[1]


def over(event: dict) -> tuple[str, str | None] | None:
    """(how the task ended, why it paused) when this event ends the run; the voice's own pauses do not."""
    match event:
        case {"type": "paused", "reason": reason} if reason not in VOICE_PAUSES:
            return "a pause", reason
        case {"type": "done"}:
            return "done", None
        case {"type": ending} if ending in ENDINGS:
            return f"{ending}: {event.get('reason')}", None
    return None


def converse(bridge: VoiceBridge, task: str, timeout: float, log_file: Path) -> tuple[str, int, str | None]:
    """(how the task ended, takeover questions, why it paused)."""
    takeovers, asked = 0, False
    for event in heard(bridge, timeout, log_file):
        if (reply := as_overlay(event, task, asked)) is not None:
            asked |= reply["type"] == "start"
            takeovers += reply.get("allow") is False
            bridge.send(reply)
        if (ended := over(event)) is not None:
            return ended[0], takeovers, ended[1]
    return "timeout" if asked else "no task: the voice started none", takeovers, None


def by_voice(apps: tuple[str, ...], task: str, timeout: float, out: Path) -> tuple[str, int, str | None]:
    os.environ.update(STREAMING)
    logs = out / f"{task}.logs"
    logs.mkdir()
    with tempfile.TemporaryDirectory(prefix="qa-background-") as scratch:
        pcm = recording(SENTENCE, "Samantha", Path(scratch))
    with closing(VoiceBridge(ROOT, logs, apps)) as bridge:
        bridge.voice_on()
        speaking = threading.Thread(target=speak, args=(pcm, bridge.send, time.time, time.sleep))
        speaking.start()
        try:
            return converse(bridge, task, timeout, out / f"{task}.events.jsonl")
        finally:
            speaking.join()
