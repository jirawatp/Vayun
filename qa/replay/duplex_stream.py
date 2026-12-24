"""Feed two synthetic, mono PCM16 16 kHz WAVs through the app's voice_pcm protocol.

The second interrupts the first reply. No microphone, speaker or desktop. The
speaker clock counts actual 24 kHz samples until the native cut event. Use --fake for a scripted Qwen peer.
Live runs with Gemini or Qwen cost money and require explicit permission.
"""
import argparse
import asyncio
import base64
import json
import os
import sys
import time
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from openskydive_bridge import realtime_backend, local_words, speech_detect
from openskydive_bridge.fake_agent import FakeAgent
from openskydive_bridge.live_voice import LiveVoice
from openskydive_bridge.protocol import parse_command
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.session import Session


def clip(path):
    with wave.open(str(path), "rb") as wav:
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (16000, 1, 2):
            raise ValueError("expected PCM16 mono at 16 kHz")
        pcm = wav.readframes(wav.getnframes())
    return [pcm[i:i+640].ljust(640, b"\0") for i in range(0, len(pcm), 640)]


class Rows(FakeAgent):
    row = 1

    def steer(self, text):
        if "second row" not in text.lower() and "第二行" not in text:
            return False
        self.at_change = len(self.read)
        self.row = 2
        return True

    async def run(self, query, conversation_id, on_event, authorize):
        while True:
            if await authorize("Read row", "app.read()") is None:
                self.read.append(self.row)
                if self.row == 2 and len(self.read) >= self.at_change + 5:
                    assert 1 in self.read[:self.at_change]
                    assert self.read[self.at_change:] == [2] * 5
                    return "Read row two"
            await asyncio.sleep(.05)


async def replay(args):
    agent = Rows([])
    agent.read = []
    stats = dict(samples=0, interrupted=False, taken=False, changed=False, cuts=0)
    playing_until = 0.0
    tasks = set()

    async def send(kind, **fields):
        await session.handle(parse_command(json.dumps(dict(dir="command", type=kind, **fields))))

    def emit(event):
        nonlocal playing_until
        now = time.monotonic()
        if event.type == "voice_audio":
            samples = len(base64.b64decode(event.fields["pcm"])) // 2
            playing_until = max(playing_until, now) + samples / 24000
            stats["samples"] += samples
        elif event.type == "voice_cut":
            stats["cuts"] += 1
            if playing_until > now:
                stats["interrupted"] = True
                stats["cut_ms_remaining"] = round((playing_until-now)*1000)
            playing_until = 0
        elif event.type == "voice_steer":
            tasks.add(asyncio.create_task(send("follow_up", task="rows", text=event.fields["text"], steer=True)))
        elif event.type == "steer":
            stats["taken"] = event.fields["state"] == "taken"
        elif event.type == "voice_intent":
            stats.setdefault("intents", []).append((event.fields["intent"], event.fields["done"]))

    provider = "qwen" if args.fake else args.backend

    def build(hands, em):
        if args.fake:
            from qwen_script import ScriptedQwen
            factory = lambda: ScriptedQwen(args.language)
            live = LiveVoice(factory, hands, em, cap_usd_per_hour=args.cap)
        else:
            env = dict(os.environ, VAYUN_LIVE_BACKEND=provider)
            factory = lambda: realtime_backend.create_backend(env)
            live = LiveVoice(factory, hands, em, cap_usd_per_hour=args.cap,
                             detector_factory=speech_detect.default_detector,
                             spotter=local_words.default_spotter, require_local=True)
        live.providers = {provider: factory}
        return live

    session = Session(agent, emit, scope=EveryApp(), live_voice=build)
    live = session.live
    if args.fake:
        first = second = [bytes(640)] * 8 + [b"\x00\x20" * 320] * 16
        stats.update(scripted=True, language=args.language)
    else:
        first, second = clip(args.first), clip(args.second)
    try:
        await send("set_live_voice", on=True, voice_provider=provider)
        if not live.on:
            raise RuntimeError("local voice unavailable")
        if live._loading is not None:
            await live._loading
        await send("start", task="rows", text="Read the first row", mode="act")
        started = time.monotonic()
        change = None
        for n in range(1600):
            if change is None and playing_until > time.monotonic():
                change = n
            if change is not None and n-change < len(second):
                pcm = second[n-change]
            elif change is None and n < len(first):
                pcm = first[n]
            else:
                pcm = bytes(640)
            await send("voice_pcm", pcm=base64.b64encode(pcm).decode("ascii"))
            await asyncio.sleep(max(0, started+(n+1)*.02-time.monotonic()))
            if change is not None and session._arbiter.paused and stats["cuts"] >= 2:
                stats["held"] = True
            if not live.on or 2 in agent.read:
                break
        stats["changed"] = 2 in agent.read
        await asyncio.sleep(1)
    finally:
        await session.close()
        await asyncio.gather(*tasks)
        stats["usd"] = live._ledger.hour()
        print(json.dumps(stats))
    return all(stats.get(k) for k in ("interrupted", "held", "taken", "changed"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path, nargs="?")
    parser.add_argument("second", type=Path, nargs="?")
    parser.add_argument("--backend", choices=["gemini", "qwen"], default="gemini")
    parser.add_argument("--fake", action="store_true", help="scripted Qwen events and synthetic PCM only")
    parser.add_argument("--language", choices=["en", "zh"], default="en")
    parser.add_argument("--cap", type=float, default=.05)
    args = parser.parse_args()
    if not args.fake and not (args.first and args.second):
        parser.error("two WAVs required for a live replay")
    raise SystemExit(0 if asyncio.run(replay(args)) else 1)
