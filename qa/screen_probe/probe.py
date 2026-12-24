"""Screen-to-voice probe for Qwen Omni realtime (qwen3.8-omni-flash-realtime): what showing the screen to the voice
session costs and buys. QA only; the product code is not changed by this script.

  DASHSCOPE_API_KEY=... DASHSCOPE_REGION=... DASHSCOPE_WORKSPACE_ID=... \
    python3 qa/screen_probe/probe.py capacity --shots DIR --audio DIR --out FILE [--fps 0.5,1,2] [--size big,small]
    python3 qa/screen_probe/probe.py designs  --shots DIR --audio DIR --out FILE [--designs a,b,c] [--seeds 12,13,14,15]

Or with VAYUN_QWEN_URL set to a loopback relay (qa/demo/live_relay.py) and DASHSCOPE_API_KEY its token.

shots: PNGs from shots.mjs (whiteboard-<seed>.png, inbox-12.png). audio: 16 kHz mono 16-bit WAVs (deictic.wav
"换成屏幕上方那个蓝色的圆点。", what.wav "屏幕上这是什么？").

capacity: one connection per (fps, size). For DURATION seconds a frame turn every 1/fps s: 100 ms of silence
(input_audio_buffer.append), the JPEG (input_image_buffer.append), input_audio_buffer.commit; never response.create.
At QUESTION_AT s, while frames keep flowing, the spoken question (what.wav) as its own turn plus response.create.
Records per frame: JPEG bytes, base64 message bytes, commit -> input_audio_buffer.committed; any response.created that
we did not ask for; every error (text kept, e.g. "Turn queue overflow"); the question's reply latencies and usage.

designs: one connection per (design, case, seed). Cases: deictic (task running, the voice session's running rules,
whiteboard seed) and idle (no task, "屏幕上这是什么？").
  a  continuous 1 fps frame turns (as capacity) for LEAD seconds before the question; the question turn has no image
  b  no frames; the latest frame goes inside the question's own turn (after the first 200 ms of its audio)
  c  no frames at all (today's voice session; deictics are left to the brain)
Records: transcript, what the model said, the tool it called and its text, latencies from the question's commit to
first audio / call / done, usage and price, bytes of pictures sent.

One JSON line per run in FILE. No key, header or body is written; transcripts and model words are.
"""
from __future__ import annotations

import argparse
import asyncio
import base64
import io
import json
import os
import sys
import time
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from openskydive_bridge import live_qwen  # noqa: E402
from openskydive_bridge.live_port import INSTRUCTIONS, TOOLS  # noqa: E402

SILENCE = bytes(3200)  # 100 ms at 16 kHz s16le
SIZES = {"big": ((1280, 720), 70), "mid": ((960, 540), 60), "small": ((640, 360), 60)}


def jpeg(png: Path, size: str) -> bytes:
    from PIL import Image

    (w, h), q = SIZES[size]
    img = Image.open(png).convert("RGB")
    if img.size != (w, h):
        img = img.resize((w, h), Image.LANCZOS)
    buf = io.BytesIO()
    img.save(buf, "JPEG", quality=q)
    return buf.getvalue()


def pcm(path: Path) -> bytes:
    with wave.open(str(path)) as w:
        assert w.getframerate() == 16000 and w.getnchannels() == 1 and w.getsampwidth() == 2, path
        return w.readframes(w.getnframes())


def session(running: bool | None) -> dict:
    live = live_qwen.QwenLive({})
    live._instructions, live._tools = INSTRUCTIONS, TOOLS
    state = None if running is None else ("running" if running else "idle")  # live_qwen takes the state by name
    return {**live._settings(state), "modalities": ["text", "audio"],
            "input_audio_transcription": {"model": "qwen3-asr-flash-realtime"},
            "audio": {"input": {"format": {"type": "pcm", "sample_rate": 16000, "channels": 1, "sample_format": "s16le",
                                           "packing": "interleaved", "channel_layout": "mono"}},
                      "output": {"voice": "Tina", "format": {"type": "pcm", "sample_rate": 24000}}}}


class Conn:
    """One realtime connection; records every server event with its arrival time."""

    def __init__(self, env: dict):
        self.env = env
        self.ws = None
        self.events: list[tuple[float, dict]] = []
        self.sent_bytes = 0
        self.image_bytes = 0
        self.images = 0
        self.waiters: list[tuple[callable, asyncio.Future]] = []

    async def open(self, running):
        import websockets

        self.ws = await websockets.connect(live_qwen.address(self.env), open_timeout=15, max_size=8 << 20,
                                           additional_headers={"Authorization": "Bearer " + self.env["DASHSCOPE_API_KEY"]})
        self.reader = asyncio.create_task(self._read())
        await self.send("session.update", session=session(running))
        await self.wait(lambda e: e["type"] in ("session.updated", "error"), 15)

    async def _read(self):
        try:
            async for raw in self.ws:
                e = json.loads(raw)
                if e.get("type") == "response.audio.delta":
                    e = {**e, "delta": len(e["delta"])}
                self.events.append((time.monotonic(), e))
                for test, fut in list(self.waiters):
                    if not fut.done() and test(e):
                        fut.set_result(e)
        except Exception as error:  # noqa: BLE001
            self.events.append((time.monotonic(), {"type": "closed", "why": type(error).__name__}))

    async def wait(self, test, timeout):
        fut = asyncio.get_running_loop().create_future()
        self.waiters.append((test, fut))
        try:
            return await asyncio.wait_for(fut, timeout)
        except TimeoutError:
            return None
        finally:
            self.waiters.remove((test, fut))

    async def send(self, kind, **fields):
        msg = json.dumps(dict(type=kind, **fields))
        self.sent_bytes += len(msg)
        await self.ws.send(msg)

    async def audio(self, data: bytes, chunk=3200):
        for i in range(0, len(data), chunk):
            await self.send("input_audio_buffer.append", audio=base64.b64encode(data[i:i + chunk]).decode())

    async def image(self, data: bytes):
        self.image_bytes += len(data)
        self.images += 1
        await self.send("input_image_buffer.append", image=base64.b64encode(data).decode())

    async def frame_turn(self, data: bytes) -> float:
        await self.audio(SILENCE)
        await self.image(data)
        t = time.monotonic()
        await self.send("input_audio_buffer.commit")
        return t

    async def close(self):
        try:
            await asyncio.wait_for(self.ws.close(), 2)
        except Exception:  # noqa: BLE001
            pass
        self.reader.cancel()


def reply_summary(conn: Conn, t0: float, response_id: str | None = None) -> dict:
    """What came back after t0 for the first response created after it (or the one named)."""
    out = {"said": "", "calls": [], "heard": "", "first_audio_s": None, "first_text_s": None, "call_s": None,
           "done_s": None, "usage": None, "usd": None, "errors": [], "kinds": []}
    rid = response_id
    for t, e in conn.events:
        if t < t0:
            continue
        k = e.get("type")
        if k == "error":
            out["errors"].append(e.get("error", e))
        if k == "conversation.item.input_audio_transcription.completed" and not out["heard"]:
            out["heard"] = e.get("transcript", "")
        if k == "response.created" and rid is None:
            rid = e["response"]["id"]
        if rid is None or e.get("response_id", (e.get("response") or {}).get("id")) != rid:
            continue
        if not k.endswith(".delta"):
            out["kinds"].append(k)
        if k == "response.audio.delta" and out["first_audio_s"] is None:
            out["first_audio_s"] = round(t - t0, 3)
        if k in ("response.audio_transcript.delta", "response.text.delta"):
            out["first_text_s"] = out["first_text_s"] or round(t - t0, 3)
            out["said"] += e.get("delta", "")
        if k == "response.function_call_arguments.done":
            out["call_s"] = out["call_s"] or round(t - t0, 3)
            out["calls"].append({"name": e.get("name"), "args": e.get("arguments")})
        if k == "response.done":
            out["done_s"] = round(t - t0, 3)
            usage = e["response"].get("usage")
            if usage:
                out["usage"] = usage
                out["usd"] = round(live_qwen.price(usage, conn.env["DASHSCOPE_REGION"]), 6)
            break
    return out


async def question(conn: Conn, speech: bytes, frame: bytes | None) -> tuple[float, dict]:
    if frame is not None:
        await conn.audio(speech[:6400])  # 200 ms in, as the product sends a frame only after audio started
        await conn.image(frame)
        await conn.audio(speech[6400:])
    else:
        await conn.audio(speech)
    await conn.audio(bytes(9600))  # the detector's 300 ms of quiet before end of speech
    t0 = time.monotonic()
    await conn.send("input_audio_buffer.commit")
    await conn.send("response.create")
    await conn.wait(lambda e: e["type"] == "response.done" or e["type"] == "error", 30)
    return t0, reply_summary(conn, t0)


async def capacity(args, env, out):
    shots = sorted(Path(args.shots).glob("*.png"))
    speech = pcm(Path(args.audio) / "what.wav")
    for size in args.size.split(","):
        frames = [jpeg(p, size) for p in shots]
        for fps in [float(x) for x in args.fps.split(",")]:
            conn = Conn(env)
            await conn.open(None)
            start = time.monotonic()
            commits = []
            asked = None
            n = 0
            next_at = start
            q_task = None
            while time.monotonic() - start < args.duration:
                now = time.monotonic()
                if asked is None and now - start >= args.question_at:
                    asked = True
                    q_task = asyncio.create_task(question(conn, speech, None))
                if q_task is None or q_task.done():
                    if now >= next_at:
                        commits.append(await conn.frame_turn(frames[n % len(frames)]))
                        n += 1
                        next_at += 1 / fps
                else:
                    next_at = max(next_at, now)  # no frame inside a speech turn
                await asyncio.sleep(0.02)
            q = await q_task if q_task else (None, None)
            await asyncio.sleep(3)  # late acks / unwanted replies
            acks = [t for t, e in conn.events if e.get("type") == "input_audio_buffer.committed"]
            lat = []
            ack_times = sorted(acks)
            for c in commits:
                later = [a for a in ack_times if a >= c]
                if later:
                    lat.append(later[0] - c)
                    ack_times.remove(later[0])
            created = [e for t, e in conn.events if e.get("type") == "response.created"]
            errors = [e.get("error", e) for t, e in conn.events if e.get("type") == "error"]
            closed = [e for t, e in conn.events if e.get("type") == "closed"]
            rec = {"mode": "capacity", "size": size, "fps": fps, "duration_s": args.duration, "frames": n,
                   "jpeg_bytes": [len(f) for f in frames], "msg_bytes_per_frame": round(conn.sent_bytes / max(n, 1)),
                   "sent_bytes": conn.sent_bytes, "acks": len(acks),
                   "ack_ms": sorted(round(x * 1000) for x in lat),
                   "responses_created": len(created), "unwanted_responses": max(0, len(created) - (1 if q[1] else 0)),
                   "errors": errors, "closed": closed, "question": q[1]}
            out.write(json.dumps(rec, ensure_ascii=False) + "\n")
            out.flush()
            print(json.dumps({k: rec[k] for k in ("size", "fps", "frames", "acks", "unwanted_responses")}),
                  "errors", len(errors), "q", (q[1] or {}).get("first_audio_s"), (q[1] or {}).get("usage"), flush=True)
            await conn.close()


async def designs(args, env, out):
    speech = {"deictic": pcm(Path(args.audio) / "deictic.wav"), "idle": pcm(Path(args.audio) / "what.wav")}
    for rep in range(args.reps):
        for seed in [int(s) for s in args.seeds.split(",")]:
            frame = jpeg(Path(args.shots) / f"whiteboard-{seed}.png", args.frame_size)
            for case in args.cases.split(","):
                for design in args.designs.split(","):
                    conn = Conn(env)
                    await conn.open(case == "deictic")
                    t_open = time.monotonic()
                    if design == "a":
                        for i in range(args.lead):
                            await conn.frame_turn(frame)
                            await asyncio.sleep(1)
                    t0, r = await question(conn, speech[case], frame if design == "b" else None)
                    created = [e for t, e in conn.events if e.get("type") == "response.created"]
                    rec = {"mode": "designs", "design": design, "case": case, "seed": seed, "rep": rep,
                           "frame_bytes": len(frame), "images": conn.images, "image_bytes": conn.image_bytes,
                           "sent_bytes": conn.sent_bytes, "responses_created": len(created),
                           "session_s": round(time.monotonic() - t_open, 1), **r}
                    out.write(json.dumps(rec, ensure_ascii=False) + "\n")
                    out.flush()
                    print(design, case, seed, rep, "heard", r["heard"], "| said", r["said"], "| calls", r["calls"],
                          "| audio", r["first_audio_s"], "call", r["call_s"], "usd", r["usd"],
                          "in", (r["usage"] or {}).get("input_tokens"), flush=True)
                    await conn.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["capacity", "designs"])
    ap.add_argument("--shots", required=True)
    ap.add_argument("--audio", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--fps", default="0.5,1,2")
    ap.add_argument("--size", default="big,small")
    ap.add_argument("--duration", type=float, default=60)
    ap.add_argument("--question-at", type=float, default=40)
    ap.add_argument("--designs", default="a,b,c")
    ap.add_argument("--cases", default="deictic,idle")
    ap.add_argument("--seeds", default="12,13,14,15")
    ap.add_argument("--reps", type=int, default=1)
    ap.add_argument("--lead", type=int, default=10)
    ap.add_argument("--frame-size", default="big")
    args = ap.parse_args()
    env = {k: v for k, v in os.environ.items() if k.startswith(("DASHSCOPE_", "VAYUN_QWEN"))}
    with open(args.out, "a") as out:
        asyncio.run(capacity(args, env, out) if args.mode == "capacity" else designs(args, env, out))


if __name__ == "__main__":
    main()
