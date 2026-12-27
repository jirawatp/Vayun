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
from weakref import finalize

RATE = 16_000
BLOCK_MS = 20
BLOCK_BYTES = 640
_HERE = Path(__file__).resolve().parent
_API = _HERE.parent / "runtime/Lib/site-packages/sherpa_onnx/lib/sherpa-onnx-c-api.dll"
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
    for fn, result, args in (
        (dll.vayun_speech_abi, u32, ()),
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
    if dll.vayun_speech_abi() != 1:
        raise OSError("Incompatible Windows speech worker")
    return dll


def _paths(path):
    if path is None:
        raise FileNotFoundError("Missing speech model")
    api = str(_API).encode()
    model = str(Path(path).absolute()).encode()
    return api, len(api), model, len(model)


def check_native():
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
