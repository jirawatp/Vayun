"""Long spoken starts through the real QwenLive, sent in 20/100/200 ms pieces, interleaved: commit lag and speech end
to call. QA only: the key or relay token comes from the environment (DASHSCOPE_API_KEY, VAYUN_QWEN_URL, ...).

    python qa/replay/qwen_chunk_ab.py --rounds 4 --chunks 20,100,200 --out ab.jsonl zh/request.wav en/request.wav
"""
import argparse
import asyncio
import json
import os
import sys
import time
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from openskydive_bridge import live_qwen  # noqa: E402
from openskydive_bridge.live_port import INSTRUCTIONS, TOOLS  # noqa: E402


class Timed(live_qwen.QwenLive):
    """Notes when the server says it has the whole sentence."""

    committed_at = None

    async def receive(self, event):
        if event.get("type") == "input_audio_buffer.committed" and self.committed_at is None:
            self.committed_at = time.monotonic()
        await super().receive(event)


async def turn(env, pcm: bytes, chunk_ms: int) -> dict:
    events = []
    done = asyncio.Event()

    async def on(e):
        events.append((time.monotonic(), e.kind, e.name if e.kind == "call" else ""))
        if e.kind in ("turn_done", "closed"):
            done.set()

    b = Timed(env)
    b.bind_task_state(lambda: False, lambda: False, lambda: False)
    t_open = time.monotonic()
    await b.open(INSTRUCTIONS, TOOLS, on)
    opened = time.monotonic() - t_open
    await b.speech_start()
    frame, step = 640, chunk_ms * 32  # 20 ms of 16 kHz PCM16 arrives at a time, as from the mic
    t0 = time.monotonic()
    piece, backlog = b"", 0.0
    for i in range(0, len(pcm), frame):
        piece += pcm[i:i + frame]
        if len(piece) >= step:
            await b.audio(piece)
            piece = b""
            backlog = max(backlog, b.send_backlog_s())
        wait = t0 + (i // frame + 1) * 0.02 - time.monotonic()
        if wait > 0:
            await asyncio.sleep(wait)
    if piece:
        await b.audio(piece)
    end = time.monotonic()
    await b.speech_end()
    try:
        await asyncio.wait_for(done.wait(), 40)
    except TimeoutError:
        pass
    await b.close()
    first = lambda kind: next((t for t, k, _ in events if k == kind), None)  # noqa: E731
    call, heard = first("call"), first("heard")
    return {"chunk_ms": chunk_ms, "audio_s": round(len(pcm) / 32000, 2), "open_s": round(opened, 2),
            "send_late_s": round(end - t0 - len(pcm) / 32000, 2), "max_backlog_s": round(backlog, 2),
            "commit_lag_s": round(b.committed_at - end, 2) if b.committed_at else None,
            "heard_s": round(heard - end, 2) if heard else None, "call_s": round(call - end, 2) if call else None,
            "call": next((n for _, k, n in events if k == "call"), None)}


async def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("wavs", nargs="+")
    ap.add_argument("--rounds", type=int, default=4)
    ap.add_argument("--chunks", default="20,100,200")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    env = dict(os.environ)
    pcms = []
    for path in a.wavs:
        w = wave.open(path)
        assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (16000, 1, 2), path
        pcms.append((Path(path).parent.name, w.readframes(w.getnframes())))
    with open(a.out, "a", encoding="utf-8") as f:
        for r in range(a.rounds):
            for chunk in [int(c) for c in a.chunks.split(",")]:
                for lang, pcm in pcms:
                    try:
                        rec = await turn(env, pcm, chunk)
                    except Exception as error:  # noqa: BLE001 - a failed turn is a result
                        rec = {"chunk_ms": chunk, "error": type(error).__name__}
                    rec.update(round=r, lang=lang, t=round(time.time(), 1))
                    f.write(json.dumps(rec) + "\n")
                    f.flush()
                    print(json.dumps(rec), flush=True)
                    await asyncio.sleep(1.0)


if __name__ == "__main__":
    asyncio.run(main())
