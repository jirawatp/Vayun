"""Compare the packaged Windows playback controller with the Python reference.

Run with the guarded Windows build or staged Python -I -B -S. All samples,
deadlines, reply IDs and words are synthetic. No device or model is needed.
"""
import hashlib
import importlib
import itertools
import math
from pathlib import Path
import random
import re
import struct
import sys
from types import ModuleType

ROOT = Path(__file__).resolve().parents[1]
STAGE = ROOT / "src-tauri/target/release/bridge"
HAN = re.compile(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]")
WORD = re.compile(r"[^\W\d_]+(?:'[^\W\d_]+)?")
PHRASES = (
    "", " ", "\t", "ok", "stop", "ＳＴＯＰ", "don't stop", "hold on", "hold on please",
    "停一下", "嗯", "好的", "停车场在哪里", "一二三四五六", "一二三四五六七", "はい", "안녕하세요",
    "one two three four", "one two three four five", "one 42 two's three_four", "go on จริงไหม", "لا تنتظر",
)
DURATIONS = (0.0, 0.02, 0.1, math.nextafter(0.1, 1), math.nextafter(0.6, 0), 0.6, 0.62, 1.999, 2.0, 3.5)


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O during playback checks")


def load(package, source, module):
    root = ModuleType(package)
    root.__path__ = [str(source)]
    sys.modules[package] = root
    loaded = importlib.import_module(package + "." + module)
    assert Path(loaded.__file__).resolve() == source / (module + ".py")
    return loaded


def tone(sample, count=320):
    return struct.pack("<h", sample) * count


def predicates(ref, native, rng):
    levels = (-32768, -1305, -1024, -655, -129, -128, -1, 0, 128, 129,
              654, 655, 1023, 1024, 1304, 1305, 32767)
    frames = [b"", struct.pack("<" + "h" * len(levels), *levels)]
    for n in levels:
        frames.extend((tone(n, 1), tone(n), tone(32767, 4480) + tone(n)))
    frames.extend(rng.randbytes(2 * rng.randrange(1, 481)) for _ in range(128))
    for i, pcm in enumerate(frames):
        assert native.faint_audio(pcm) == ref.faint_audio(pcm), i
        # Only the last 20 ms of a preroll can count towards a clear frame.
        recent = memoryview(pcm[-640:]).cast("h")
        level = math.sqrt(sum(s * s for s in recent) / len(recent)) if recent else 0.0
        assert native.frame_level(pcm) == (level, level >= 655, level >= 1305), i

    count = 0
    for text, seconds in itertools.product(PHRASES, DURATIONS):
        for final in (False, True):
            assert native.possible_ack(text, seconds, final) == ref.possible_ack(text, seconds, final)
        han = len(HAN.findall(text))
        words = len(WORD.findall(HAN.sub(" ", text)))
        for holding in (False, True):
            expected = seconds < 2.0 and (holding or (han <= 6 and words <= 4))
            assert native.keep_local(text, holding, seconds) == expected, (text, holding, seconds)
        count += 1
    print("Matched", len(frames), "PCM levels and faint checks and", count, "phrase and duration pairs")


def expected_cut(ref, overlap, pcm, text, seconds, speaking):
    """Return (cut, cut before the endpoint) from the original _preview_speech."""
    if overlap.protecting and (not ref.faint_audio(pcm) or ref.hold(text)):
        return True, True
    if speaking:
        if not overlap.checking:
            return False, False
        overlap.observe(pcm, text, seconds)
        return not ref.possible_ack(text, seconds), False
    if not overlap.checking or ref.possible_ack(text, seconds, final=True) or (overlap.faint and not text):
        overlap.checking = False
        return False, False
    return True, False


def expected_end(ref, overlap, text, seconds, spotting, stopped, deadline):
    if not spotting:
        stopped = False
    elif text:
        stopped = ref.hold(text)
        if not stopped and not overlap.protecting and not ref.possible_ack(text, seconds, final=True):
            overlap.awaiting_until = deadline
    overlap.protecting = False
    return stopped


def state(o):
    return (o.until, o.awaiting_until, o.reply, o.checking, o.faint,
            o.pending_words, o.protecting)


def traces(ref, native, rng):
    pairs = [(ref.Overlap(), native.Overlap()) for _ in range(2)]
    steps = packets = cuts = 0

    def step(slot, op, *args):
        nonlocal steps, packets, cuts
        old, new = pairs[slot]
        steps += 1
        if op == "preview":
            expected, first = expected_cut(ref, old, *args)
            assert new.preview(*args) is expected, (steps, slot, op)
            assert new.cut_first is first, (steps, slot, op, first)
            if expected:
                cuts += 1
                old.reset()
                new.reset()  # the session's _cut_reply resets before interrupting
        elif op == "end_preview":
            stopped = expected_end(ref, old, *args)
            assert new.end_preview(*args) is stopped, (steps, slot, op, args)
        elif op == "playback":
            packets += 1
            result = new.playback(*args)
            assert isinstance(result, bytes) and result == old.playback(*args), (steps, slot, op)
        elif op == "set":
            for instance in (old, new):
                setattr(instance, *args)
        else:
            getattr(old, op)(*args)
            getattr(new, op)(*args)
        # A reset or a cut in one session must not affect the other.
        for i, (left, right) in enumerate(pairs):
            assert state(left) == state(right), (steps, slot, op, i, state(left), state(right))

    step(0, "set", "awaiting_until", 12.0)
    step(0, "playback", tone(-128), 2.0)
    assert pairs[0][1].awaiting_until == 12.0
    for _ in range(36):
        step(0, "playback", tone(-129, 4800), 2.0)
    assert pairs[0][1].until == 2.0 + 6.4
    step(0, "start", math.nextafter(8.4, 0), 2**36 + 5)
    step(1, "playback", tone(32767), 1.0)
    step(1, "start", 1.1, 1)
    # Include negative values where floor division differs from truncation.
    mixed = struct.pack("<10h", -32768, -65, -63, -9, -1, 0, 7, 8, 64, 32767)
    step(0, "observe", tone(1023), "", 0.1)
    step(0, "playback", mixed, 8.4)
    step(1, "preview", tone(1023), "stop", 0.02, True)
    step(0, "observe", tone(-1024), "ok", 0.12)
    step(0, "playback", mixed, 8.4)
    step(0, "preview", tone(0), "ok", 0.2, False)
    step(0, "start", pairs[0][0].until, 3)
    assert not pairs[0][1].checking and pairs[0][1].reply is None
    step(0, "reset")

    # A single packet across the native buffer boundary. Only its last sample
    # is audible, but the deadline includes the whole packet, up to the cap.
    step(0, "playback", mixed, 1.0)
    step(0, "start", 1.01, 7)
    step(0, "set", "awaiting_until", 10.0)
    step(0, "playback", bytes(1024 * 1024) + tone(-129, 1), 1.02)
    assert pairs[0][1].until == 1.02 + 6.4 and pairs[0][1].awaiting_until == 0.0
    bad = bytes([1])
    current = pairs[0][1]
    for fn, args in ((native.frame_level, (bad,)), (native.faint_audio, (bad,)),
                     (current.playback, (bad, 3.0)), (current.observe, (bad, "ok", 0.2)),
                     (current.preview, (bad, "stop", 0.2, True))):
        try:
            fn(*args)
        except ValueError:
            pass
        else:
            raise AssertionError(("accepted incomplete PCM16 sample", fn.__name__))
        assert state(current) == state(pairs[0][0]), fn.__name__
    step(0, "reset")

    for protected, spotting, stopped, text, seconds in itertools.product(
            (False, True), (False, True), (False, True), ("", "ok", "wait", "continue"), (0.1, 0.6)):
        step(0, "set", "awaiting_until", 11.0)
        step(0, "set", "protecting", protected)
        step(0, "end_preview", text, seconds, spotting, stopped, 19.0)

    for protected, speaking, text, level, seconds in itertools.product(
            (False, True), (False, True), ("", "嗯", "wait"), (1023, -1024), (0.1, 0.12, 0.6)):
        step(1, "reset")
        step(1, "playback", mixed, 6.0)
        step(1, "start", 6.01, 4)
        step(1, "set", "protecting", protected)
        step(1, "preview", tone(level), text, seconds, speaking)

    clock = [9.0, 9.0]
    for i in range(1800):
        slot = rng.randrange(2)
        clock[slot] += rng.choice((0.0, 0.02, 0.04, 0.2, 0.6))
        now = clock[slot]
        op = rng.choice(("playback", "playback", "start", "observe", "preview", "preview", "protect", "reset"))
        if op == "playback":
            step(slot, op, rng.randbytes(2 * rng.choice((0, 1, 320, 960, 4800))), now)
        elif op == "start":
            step(slot, op, now, rng.choice((None, 0, i + 1)))
        elif op in ("observe", "preview"):
            sample = tone(rng.choice((-32768, -1024, 0, 1023, 1024, 32767)))
            text, seconds = rng.choice(PHRASES), rng.choice(DURATIONS)
            if op == "preview":
                step(slot, op, sample, text.strip(), seconds, rng.choice((True, False)))
            else:
                step(slot, op, sample, text, seconds)
        elif op == "protect":
            step(slot, "set", "awaiting_until", now + 8)
            step(slot, "set", "protecting", True)
        else:
            step(slot, op)
    for i in (0, 1):
        step(i, "reset")
        assert state(pairs[i][1]) == (0.0, 0.0, None, False, False, False, False)
    assert cuts > 0
    print("Matched", steps, "interleaved transitions including", packets, "PCM packets and", cuts, "cuts")


def main():
    if (sys.platform != "win32" or not sys.flags.isolated or not sys.flags.dont_write_bytecode
            or not sys.flags.no_site or sys.flags.optimize or sys.argv[1:] not in ([], ["--fixture"])):
        sys.exit("Use the guarded Windows build Python -I -B -S with optional --fixture")
    sys.addaudithook(offline)
    fixture = bool(sys.argv[1:])
    source = ROOT / "build/voice-playback/candidate" if fixture else STAGE / "openskydive_bridge"
    assert not source.is_symlink() and not source.is_junction()
    for name in ("voice_decide.py", "voice_numbers.py", "speech_detect.py", "vayun_speech.dll"):
        file = source / name
        expected = ROOT / ("build/speech/release" if file.suffix == ".dll" else "bridge/windows") / name
        assert not file.is_symlink() and file.read_bytes() == expected.read_bytes(), name
    if not fixture:
        assert not any(source.glob("voice_overlap.*"))
        assert not any((source / "__pycache__").glob("voice_overlap.*"))
    print("Speech DLL SHA-256", hashlib.sha256((source / "vayun_speech.dll").read_bytes()).hexdigest())
    ref = load("reference", ROOT / "bridge/openskydive_bridge", "voice_overlap")
    native = load("native", source, "speech_detect")
    rng = random.Random(48000)
    predicates(ref, native, rng)
    traces(ref, native, rng)


if __name__ == "__main__":
    main()
