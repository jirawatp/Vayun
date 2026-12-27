"""No-device smoke check for the staged Windows speech stack. Never opens a model."""
import os
from pathlib import Path
import sys


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O during the speech check")


def main():
    if sys.platform != "win32" or not (sys.flags.isolated and sys.flags.dont_write_bytecode and sys.flags.no_site):
        raise RuntimeError("Run with the guarded staged Windows interpreter and -I -B -S")
    sys.addaudithook(offline)
    root = Path(__file__).resolve().parents[1]
    stage = root / ("build/speech/stage" if sys.argv[1:] == ["--fixture"] else "src-tauri/target/release/bridge")
    if not (stage / "openskydive_bridge/vayun_speech.dll").is_file():
        raise RuntimeError("Missing speech worker")
    missing = stage / "no-such-test-model"
    if os.path.lexists(missing):
        raise RuntimeError("Expected an absent model")
    os.environ.update(VAYUN_VOICE_MODEL=str(missing), VAYUN_VAD_MODEL=str(missing))
    sys.path[:0] = [str(stage), str(Path(sys.executable).parent / "Lib/site-packages")]
    from openskydive_bridge import local_words, speech_detect as sd
    for module in (local_words, sd):
        assert Path(module.__file__).resolve().parent == stage / "openskydive_bridge"
    # A configured but inactive session constructs a placeholder FloorDetector.
    # Neither construction nor closing it should require loading a native library.
    from openskydive_bridge.live_voice import LiveVoice, NO_VAD_MODEL, Ledger

    def unused(*args):
        raise AssertionError("Unexpected backend access or event")

    assert sd._native.cache_info().misses == 0
    voice = LiveVoice(unused, None, unused, require_local=True, detector_factory=sd.default_detector,
                      spotter=local_words.default_spotter, ledger=Ledger(None))
    assert not voice.on and sd._native.cache_info().misses == 0, "Inactive voice loaded a DLL"
    closed = sd.SpeechDetector(onset_blocks=2, end_ms=100)
    assert closed.end_blocks == 5
    closed.close()
    closed.close()
    try:
        closed.feed(bytes(640))
    except RuntimeError:
        pass
    else:
        raise AssertionError("Closing an idle listener must prevent a late start")
    assert sd._native.cache_info().misses == 0
    assert Ledger is sd.Ledger
    book = Ledger(None, wall=lambda: 5000, mono=lambda: 1000)
    assert sd._native.cache_info().misses == 0
    sd.check_native()
    book.add(0.125)
    assert book.reserve(0.25, 0.375) and not book.reserve(0.125, 0.375)
    assert book.snapshot() == (0.375, 0.25)
    book.close()
    book.close()
    assert book.hour() == book.last() == book.BROKEN_USD
    assert not book.reserve(0.01, 1.0)
    broken = Ledger(None, mono=lambda: None)
    broken.add(1.0)
    assert not broken.reserve(0.01, 1.0) and broken.hour() == broken.BROKEN_USD
    broken.close()
    print("Idle, active, closed and failed budget handles verified", flush=True)
    print("Pinned C API and VAD/ASR exports verified", flush=True)
    assert sd._rms(b"\0\x80" * 320) == 32768.0
    assert not local_words.available() and local_words.default_spotter() is None
    for kind in ("floor", "energy"):
        d = sd.make(kind)
        d.end_blocks = 3
        pcm = b"\0\0" * 3200 + b"\0\x20" * 640 + b"\0\0" * 960
        edges = d.feed(pcm[:17]) + d.feed(pcm[17:])
        assert edges == [sd.Edge("start", 200, pcm[:640 * 12]), sd.Edge("end", 240)]
        assert not d.voiced_now and not d.speaking and d.speech_s == 0
        try:
            d.feed(memoryview(bytes(1024 * 1024 + 4)).cast("I"))
        except ValueError:
            pass
        else:
            raise AssertionError("The chunk limit must be in bytes")
        d.close()
        d.close()
        try:
            d.feed(pcm)
        except RuntimeError:
            pass
        else:
            raise AssertionError("Use after close")
    assert voice.missing_local() == NO_VAD_MODEL and not voice.on
    assert not any(key.split(".")[0] == "sherpa_onnx" for key in sys.modules)
    print("Exact edges, overrides, close and missing-model voice guard passed")


if __name__ == "__main__":
    main()
