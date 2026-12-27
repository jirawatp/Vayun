"""Short listener responses during audible speech. Never grants permission to run or resume a task."""
from __future__ import annotations

from array import array

from .voice_decide import hold

# Speech this short while a reply plays does not cut it (RFC v2: a duration, no word list): "嗯", "ok". Longer speech
# cuts it, and the ear decides what it was.
ACK_UNDER_S = 0.6
CONTINUATION_MS = 800  # how long the GPT-Live preview waits for more words it was told to expect


def possible_ack(text: str, speech_s: float, final: bool = False) -> bool:
    """Short speech, by its length alone; never a holding word (``voice_decide.HOLD``). Once the sentence has ended
    (``final``) it needs words heard: unrecognized speech may have been a "停" the recognizer missed."""
    return speech_s < ACK_UNDER_S and not hold(text) and (bool(text.strip()) or not final)


def faint_audio(pcm: bytes) -> bool:
    return all(abs(s) < 1024 for s in memoryview(pcm).cast("h"))


class Overlap:
    """Only duck a recent, audible reply. A final word decides whether to cut it."""

    def __init__(self):
        self.reset()

    def reset(self):
        self.until = 0.0
        self.checking = False
        self.faint = False
        self.pending_words = False
        self.awaiting_until = 0.0
        self.protecting = False
        self.cut_first = False
        self.reply = None  # only this turn may continue sending audio, never tools

    def start(self, now: float, reply: int | None = None):
        self.checking = now < self.until
        self.faint = self.checking
        self.reply = reply if self.checking else None

    def observe(self, pcm: bytes, text: str, speech_s: float):
        self.pending_words = not text.strip()
        # A click can trip the detector. Exempt only a blank burst <=100 ms with every
        # sample below -30 dBFS. Never use this to release a task or to discard input.
        if self.faint and (text.strip() or speech_s > 0.1 or not faint_audio(pcm)):
            self.faint = False

    def preview(self, pcm: bytes, text: str, speech_s: float, speaking: bool) -> bool:
        self.cut_first = self.protecting and (not faint_audio(pcm) or hold(text))
        if self.cut_first:
            return True
        if not self.checking:
            return False
        if speaking:
            self.observe(pcm, text, speech_s)
            return not possible_ack(text, speech_s)
        if possible_ack(text, speech_s, final=True) or (self.faint and not text):
            self.checking = False
            return False
        return True

    def end_preview(self, text: str, speech_s: float, spotting: bool, stopped: bool, deadline: float) -> bool:
        if not spotting:
            stopped = False
        elif text:
            stopped = hold(text)
            if not stopped and not self.protecting and not possible_ack(text, speech_s, final=True):
                self.awaiting_until = deadline
        self.protecting = False
        return stopped

    def playback(self, data: bytes, now: float) -> bytes:
        samples = memoryview(data).cast("h")
        if any(abs(s) > 128 for s in samples):
            self.awaiting_until = 0.0
            # Providers may send several chunks in a burst. Count queued speech with one jitter
            # margin, bounded by the native player's 32 packets of at most 200 ms each.
            self.until = min(now + 6.4, max(now + 0.16, self.until) + len(data) / 48000)
        if self.checking:
            # Keep the live playout clock running instead of queueing a burst for an ack.
            # Duck 36 dB on onset, then 18 dB once a possible acknowledgement is heard.
            divisor = 64 if self.pending_words else 8
            return array("h", (s // divisor for s in samples)).tobytes()
        return data
