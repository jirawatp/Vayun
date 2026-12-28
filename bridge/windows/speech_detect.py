"""Windows compatibility surface for the remaining live session.

Detection, waveform conversion, transcription and their model state live in
vayun_speech.dll. Loading this module never opens an audio device or a model.
"""

import ctypes as c
from dataclasses import dataclass
from functools import cache
import os
from pathlib import Path
from threading import Lock
import time
from weakref import finalize

RATE = 16_000
BLOCK_MS = 20
BLOCK_BYTES = 640
_HERE = Path(__file__).resolve().parent
_API = _HERE.parent / "windows-speech/lib/sherpa-onnx-c-api.dll"
_LIMIT = 1024 * 1024


@dataclass(frozen=True)
class Edge:
    kind: str
    at_ms: float
    preroll: bytes = b""


class _Edge(c.Structure):
    _fields_ = [("at_ms", c.c_uint64), ("kind", c.c_uint32), ("size", c.c_uint32), ("preroll", c.c_void_p)]


class _Batch(c.Structure):
    _fields_ = [("speech_s", c.c_double), ("speaking", c.c_uint32), ("voiced_now", c.c_uint32),
                ("continuation", c.c_uint32), ("count", c.c_uint32), ("events", c.POINTER(_Edge))]


class _Text(c.Structure):
    _fields_ = [("data", c.c_void_p), ("size", c.c_size_t)]


@cache
def _native():
    path = _HERE / "vayun_speech.dll"
    if path.is_symlink() or not path.is_file():
        raise OSError("Missing Windows speech worker")
    dll = c.CDLL(str(path), winmode=0x800)  # absolute name, dependencies from System32 only
    handle, u32, buf = c.c_void_p, c.c_uint32, (c.c_char_p, c.c_size_t)
    clock = (handle, c.c_double, c.c_double)
    for fn, result, args in (
        (dll.vayun_speech_abi, u32, ()),
        (dll.vayun_budget_abi, u32, ()),
        (dll.vayun_budget_new, handle, buf),
        (dll.vayun_budget_read, c.c_double, (*clock, c.POINTER(c.c_double))),
        (dll.vayun_budget_add, c.c_int32, (*clock, c.c_double)),
        (dll.vayun_budget_reserve, c.c_int32, (*clock, c.c_double, c.c_double)),
        (dll.vayun_budget_free, None, (handle,)),
        (dll.vayun_speech_check, u32, buf),
        (dll.vayun_speech_rms, c.c_double, buf),
        (dll.vayun_listener_new, handle, (u32, *buf, *buf)),
        (dll.vayun_listener_feed, u32, (handle, *buf, u32, u32, c.POINTER(_Batch))),
        (dll.vayun_listener_free, None, (handle,)),
        (dll.vayun_recognizer_new, handle, (*buf, *buf)),
        (dll.vayun_recognizer_step, u32, (handle, u32, *buf, c.POINTER(_Text))),
        (dll.vayun_recognizer_free, None, (handle,)),
    ):
        fn.argtypes, fn.restype = args, result
    if dll.vayun_speech_abi() != 1 or dll.vayun_budget_abi() != 1:
        raise OSError("Incompatible Windows speech worker")
    return dll


def _paths(path):
    if path is None:
        raise FileNotFoundError("Missing speech model")
    api = str(_API).encode()
    model = str(Path(path).absolute()).encode()
    return api, len(api), model, len(model)


def check_native():
    _playback_api()
    api = str(_API).encode()
    if not _native().vayun_speech_check(api, len(api)):
        raise OSError("Incompatible Windows speech libraries")


def _pcm(raw):
    if not isinstance(raw, (bytes, bytearray, memoryview)):
        raise ValueError("Invalid speech buffer")
    if (raw.nbytes if isinstance(raw, memoryview) else len(raw)) > _LIMIT:
        raise ValueError("Invalid speech buffer")
    return bytes(raw)


def _rms(block):
    data = _pcm(block)
    result = _native().vayun_speech_rms(data, len(data))
    if result < 0:
        raise ValueError("Invalid PCM16 block")
    return result


def silero_path():
    configured = os.environ.get("VAYUN_VAD_MODEL")
    path = Path(configured) if configured else Path.home() / ".cache/vayun/voice/silero_vad.onnx"
    return path if path.is_file() else None


class _Owner:
    # Native calls release the GIL. A cancelled asyncio.to_thread task can
    # still be running when the event loop begins handling the next utterance.
    def __init__(self):
        self._lock = Lock()
        self._free = None
        self._closed = False

    def _own(self, handle, release):
        if not handle:
            raise OSError("Could not initialize local speech processing")
        self._handle = handle
        self._free = finalize(self, release, handle)

    def close(self):
        with self._lock:
            self._closed = True
            if self._free is not None:
                self._free()


class Ledger(_Owner):
    """Budget handle for Live Voice. Idle sessions do not load the DLL."""
    BROKEN_USD = 1e9

    def __init__(self, path, wall=time.time, mono=time.monotonic):
        super().__init__()
        self._path, self._wall, self._mono = path, wall, mono
        self._broken = False

    def _start(self):
        dll = _native()
        raw = None if self._path is None else str(Path(self._path).absolute()).encode()
        handle = dll.vayun_budget_new(raw, 0 if raw is None else len(raw))
        self._own(handle, dll.vayun_budget_free)
        self._dll = dll

    def snapshot(self):
        with self._lock:
            if not self._closed and not self._broken:
                try:
                    if self._free is None:
                        self._start()
                    last = c.c_double(self.BROKEN_USD)
                    total = self._dll.vayun_budget_read(self._handle, self._wall(), self._mono(), c.byref(last))
                    return total, last.value
                except Exception:
                    self._broken = True
        return self.BROKEN_USD, self.BROKEN_USD

    def hour(self):
        return self.snapshot()[0]

    def last(self):
        return self.snapshot()[1]

    def _write(self, usd, cap=None):
        with self._lock:
            if self._closed or self._broken:
                return False
            try:
                if self._free is None:
                    self._start()
                args = self._handle, self._wall(), self._mono(), usd
                if cap is None:
                    result = self._dll.vayun_budget_add(*args)
                else:
                    result = self._dll.vayun_budget_reserve(*args, cap)
                if result in (0, 1):
                    return result == 1
            except Exception:
                pass
            # Never grant further credit after an unaccounted charge or ABI failure.
            self._broken = True
            return False

    def add(self, usd):
        self._write(usd)

    def reserve(self, usd, cap):
        return cap is not None and self._write(usd, cap)


class _Blocks(_Owner):
    def __init__(self, onset_blocks=2, end_ms=500.0):
        super().__init__()
        if onset_blocks != 2:
            raise ValueError("Native speech requires a two-block onset")
        self.end_blocks = max(1, round(end_ms / BLOCK_MS))
        self.continuation_blocks = 0
        self.speaking, self.voiced_now, self.speech_s = False, False, 0.0
        # LiveVoice creates an idle FloorDetector even with the microphone off.
        # Model-backed detectors must still prove readiness before activation.
        if self._mode >= 2:
            self._start()

    def _start(self):
        dll = _native()
        paths = _paths(silero_path()) if self._mode >= 2 else (None, 0, None, 0)
        self._own(dll.vayun_listener_new(self._mode, *paths), dll.vayun_listener_free)
        self._feed = dll.vayun_listener_feed
        self._batch = _Batch()

    def feed(self, pcm):
        data = _pcm(pcm)
        with self._lock:
            if self._closed:
                raise RuntimeError("Local speech detector closed")
            if self._free is None:
                self._start()
            batch = self._batch
            if (not self._free.alive or not 1 <= self.end_blocks <= 0xffffffff
                    or not 0 <= self.continuation_blocks <= 0xffffffff
                    or not self._feed(self._handle, data, len(data), self.end_blocks,
                                      self.continuation_blocks, c.byref(batch))):
                raise RuntimeError("Local speech detection failed")
            self.speaking, self.voiced_now = bool(batch.speaking), bool(batch.voiced_now)
            self.speech_s, self.continuation_blocks = batch.speech_s, batch.continuation
            edges = []
            if batch.count > len(data) // BLOCK_BYTES + 1:
                raise RuntimeError("Invalid event count")
            for i in range(batch.count):
                item = batch.events[i]
                if not 1 <= item.kind <= 3 or item.size > 15 * BLOCK_BYTES or (item.size and not item.preroll):
                    raise RuntimeError("Invalid speech event")
                audio = c.string_at(item.preroll, item.size) if item.size else b""
                edges.append(Edge(("start", "end", "cancel")[item.kind - 1], float(item.at_ms), audio))
            return edges


class SpeechDetector(_Blocks):
    _mode = 0


class FloorDetector(_Blocks):
    _mode = 1


class SileroDetector(_Blocks):
    _mode = 2


class EitherDetector(_Blocks):
    _mode = 3


class ConfirmDetector(_Blocks):
    _mode = 4


_DETECTORS = dict(energy=SpeechDetector, floor=FloorDetector, silero=SileroDetector,
                  either=EitherDetector, confirm=ConfirmDetector)
KINDS = tuple(_DETECTORS)


def detector(kind):
    return _DETECTORS[kind]


def make(kind):
    return detector(kind)()


def default_detector():
    try:
        return SileroDetector()
    except OSError:
        # LiveVoice checks the exact detector type before enabling a session
        # that requires Silero. Never label the fallback as a loaded model.
        return FloorDetector()


class Recognizer(_Owner):
    def __init__(self, directory):
        super().__init__()
        dll = _native()
        self._own(dll.vayun_recognizer_new(*_paths(directory)), dll.vayun_recognizer_free)
        self._step = dll.vayun_recognizer_step

    def _run(self, op, pcm=b""):
        data = _pcm(pcm)
        with self._lock:
            result = _Text()
            if (not self._free.alive or not self._step(self._handle, op, data, len(data), c.byref(result))
                    or result.size > _LIMIT or (result.size and not result.data)):
                raise RuntimeError("Local transcription failed")
            return c.string_at(result.data, result.size).decode() if result.size else ""

    def begin(self):
        self._run(0)

    def accept(self, pcm16):
        return self._run(1, pcm16)

    def finish(self):
        return self._run(2)


CONTINUATION_MS = 800


@cache
def _playback_api():
    # Keep the GIL while Rust borrows session-owned memory. These short
    # calls use no callbacks, model inference, I/O or shared playback state.
    from types import SimpleNamespace
    dll = _native()
    p, f, i, flag = c.POINTER(Overlap), c.c_double, c.c_int64, c.c_uint32
    buf = (c.c_char_p, c.c_size_t)

    def bind(name, *args):
        addr = c.cast(getattr(dll, "vayun_" + name), c.c_void_p).value
        return c.PYFUNCTYPE(c.c_int32, *args)(addr)

    if bind("playback_abi")() != 1 or c.sizeof(Overlap) != 32 or Overlap.cut_first.offset != 28:
        raise OSError("Incompatible Windows playback worker")
    return SimpleNamespace(
        normalize=bind("voice_normalize", *buf, c.c_void_p, c.c_size_t),
        start=bind("playback_start", p, f, i),
        audio=bind("playback_audio", p, *buf, f, c.c_void_p, c.c_size_t),
        level=bind("microphone_level", *buf, c.POINTER(f)),
        faint=bind("playback_faint", *buf),
        observe=bind("playback_observe", p, *buf, flag, f),
        preview=bind("playback_preview", p, *buf, *buf, f, flag),
        end=bind("playback_end", p, *buf, f, flag, flag, f),
        ack=bind("voice_ack", *buf, f, flag),
        local=bind("voice_keep_local", *buf, flag, f),
    )


def _decision(result):
    if result not in (0, 1):
        raise ValueError("Invalid playback input")
    return bool(result)


def _normalized(text):
    if not isinstance(text, str) or len(text) > 65536:
        raise ValueError("Invalid playback text")
    raw = text.encode("utf-8")
    capacity = min(65536, 64 + 32 * len(raw))
    out = c.create_string_buffer(capacity)
    used = _playback_api().normalize(raw, len(raw), out, capacity)
    if not 0 <= used <= capacity:
        raise ValueError("Invalid playback text")
    return out[:used]


def frame_level(pcm):
    data = _pcm(pcm)
    rms = c.c_double()
    flags = _playback_api().level(data, len(data), c.byref(rms))
    if flags not in (0, 1, 2):
        raise ValueError("Invalid microphone input")
    return rms.value, flags >= 1, flags >= 2


def faint_audio(pcm):
    data = _pcm(pcm)
    return _decision(_playback_api().faint(data, len(data)))


def possible_ack(text, speech_s, final=False):
    try:
        raw = _normalized(text)
        return _decision(_playback_api().ack(raw, len(raw), speech_s, final))
    except ValueError:
        return False


def keep_local(text, holding, audio_s):
    try:
        raw = text.encode()
        return _decision(_playback_api().local(raw, len(raw), holding, audio_s))
    except ValueError:
        # Failure to classify a command never releases its buffered audio.
        return True


class Overlap(c.Structure):
    _fields_ = [("until", c.c_double), ("awaiting_until", c.c_double), ("_reply", c.c_int64),
                ("checking", c.c_bool), ("faint", c.c_bool), ("pending_words", c.c_bool),
                ("protecting", c.c_bool), ("cut_first", c.c_bool)]

    def __init__(self):
        super().__init__()
        self.reset()

    def reset(self):
        self.until = self.awaiting_until = 0.
        self._reply = -1
        self.checking = self.faint = self.pending_words = self.protecting = self.cut_first = False

    @property
    def reply(self):
        return None if self._reply == -1 else self._reply

    @reply.setter
    def reply(self, value):
        self._reply = -1 if value is None else value

    def start(self, now, reply=None):
        _decision(_playback_api().start(c.byref(self), now, -1 if reply is None else reply))

    def observe(self, pcm, text, speech_s):
        data = _pcm(pcm)
        _decision(_playback_api().observe(c.byref(self), data, len(data), bool(text.strip()), speech_s))

    def preview(self, pcm, text, speech_s, speaking):
        data, raw = _pcm(pcm), _normalized(text)
        return _decision(_playback_api().preview(c.byref(self), data, len(data), raw, len(raw), speech_s, speaking))

    def end_preview(self, text, speech_s, spotting, stopped, deadline):
        raw = _normalized(text)
        return _decision(_playback_api().end(c.byref(self), raw, len(raw), speech_s, spotting, stopped, deadline))

    def playback(self, data, now):
        if not isinstance(data, bytes):
            data = _pcm(data)
        if len(data) % 2:
            raise ValueError("Invalid PCM16 block")
        if len(data) <= _LIMIT:
            return self._packet(data, now)
        # Keep the same clock for an unusually long provider packet. Every
        # chunk, including the last, spans at least 512 KiB (>6.4 s). Any
        # audible chunk therefore saturates exactly the same queue limit.
        def chunks():
            start = 0
            while len(data) - start > _LIMIT:
                end = start + _LIMIT // 2
                yield self._packet(data[start:end], now)
                start = end
            yield self._packet(data[start:], now)
        return b"".join(chunks())

    def _packet(self, data, now):
        out = c.create_string_buffer(len(data)) if self.checking else None
        used = _playback_api().audio(c.byref(self), data, len(data), now, out, len(data) if out is not None else 0)
        return out.raw if _decision(used) else data
