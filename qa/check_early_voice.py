"""Differential early-start checks, isolated Windows CPython 3.12 -I -B -S."""
import importlib
from pathlib import Path
import random
import sys
from types import ModuleType
import unicodedata

ROOT = next(p for p in Path(__file__).resolve().parents if (p / "qa/bench_speech.py").is_file())
STAGE = ROOT / "src-tauri/target/release/bridge"
STAGED_BRIDGE = STAGE / "openskydive_bridge"


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O in early speech comparison")


def load(name, *sources):
    mod = ModuleType(name)
    mod.__path__ = list(map(str, sources))
    sys.modules[name] = mod
    voice = importlib.import_module(name + ".live_voice")
    assert Path(voice.__file__).resolve().parent == sources[0]
    assert Path(voice.vd.__file__).resolve().parent == sources[0]
    return voice


def shapes(old):
    # The token scanner only distinguishes filler letters, CJK syllables,
    # apostrophes, word letters and separators. Check which non-ASCII
    # scalars can change those classes during Unicode 15 default lowering.
    letters = set("".join(old.FILLERS))
    assert "x" not in letters

    def classify(ch):
        if ch in letters or ch == "'" or old._SYLLABLE.fullmatch(ch):
            return ch
        return "x" if old._WORD.fullmatch(ch) else " "

    changes = {}
    affected = []
    count = 0
    for cp in range(128, 0x110000):
        if 0xD800 <= cp <= 0xDFFF:
            continue
        ch = chr(cp)
        count += 1
        lowered = ch.lower()
        if ch != lowered:
            result = "".join(map(classify, lowered))
            if classify(ch) != result:
                changes[ch] = result
        if lowered != ch or ch.casefold() != ch or unicodedata.decomposition(ch):
            affected.append(ch)
    assert changes == {"İ": "x "}, changes
    assert classify("σ") == classify("ς") == "x"
    print("Verified lowercase token classes for", count, "non-ASCII scalars", flush=True)
    return affected


def cases(old, affected):
    for ch in affected:
        yield "a " + ch + "b"
        yield "open " + ch + " page"
    for word in sorted(old.FILLERS | old.FILLER_CHARS):
        yield word * 4
        yield word.upper() + " open now"
        yield "打 " + word + " Calculator"
    for word in old.vd.HOLD:
        for index in range(6):
            yield word + " now" * index
            yield "哦" * index + word
    yield from ("", "   ", "เปิด เมนู บันทึก", "น้ำ", "เปิด ๑ สอง", "รอ แป๊บ นะ",
                "stopwatch and waitlist", "hold one on", "暂停一下", "请停一下", "等1一A下",
                "嗯嗯嗯嗯", "b'c'd a", "a b’c", "a b'c", "a ΐb", "a İb", "a \u0345b",
                "a ΩΣ", "a ﬃ", "a b ③", "a o\u0308h b", "a HＭ b", "a ᾀb", "a x y",
                "OPEN THE CALCULATOR", "hold on please", "hold 中 on", "เปิด เครื่อง คิดเลข")
    rng = random.Random(173)
    parts = sorted(old.FILLERS | old.FILLER_CHARS) + list(old.vd.HOLD) + [
        "Ａ", "打开", "x", "OPEN", "Calculator", "ห้าม", "คลิก", "開", "STOP", "UＨ", "НМ",
        "Ⅲ", "ß", "İ", "ΐ", "각", "ひ", "한", "98", "คำ", "İb", "a\u0345", "b'c'd", "oh",
    ]
    for _ in range(8192):
        sep = rng.choice((" ", "", "", "'", "’", "\n", "_", " / ", "２", "\u0300", "，"))
        yield sep.join(rng.choices(parts, k=rng.randrange(1, 9)))


def faults(new):
    for text in (None, 1, b"open the calculator", "open the calculator\0stop", "\ud800",
                 "open the calculator " + "a" * 65536, "\ufdfa" * 4096, "ก" * 22000):
        assert new.enough_to_start(text) is False
    numbers = importlib.import_module(new.__package__ + ".voice_numbers")
    original = numbers._api
    try:
        def unavailable():
            raise OSError("Unavailable local speech policy")
        numbers._api = unavailable
        assert new.enough_to_start("open the calculator") is False
    finally:
        numbers._api = original
    assert new.enough_to_start("open the calculator") is True


def main():
    assert (sys.platform == "win32" and sys.implementation.name == "cpython" and sys.version_info[:2] == (3, 12)
            and unicodedata.unidata_version == "15.0.0" and sys.argv[1:] in ([], ["--fixture"])
            and sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode and not sys.flags.optimize)
    sys.addaudithook(offline)
    sys.path.insert(0, str(STAGE / "runtime/Lib/site-packages"))
    candidate = ROOT / "build/early-voice/candidate" if sys.argv[1:] else STAGED_BRIDGE
    sources = {
        "speech_detect.py": "bridge/windows",
        "voice_numbers.py": "bridge/windows",
        "voice_decide.py": "bridge/windows",
        "live_voice.py": "bridge/openskydive_bridge",
        "vayun_speech.dll": "build/speech/release",
    }
    for name, source in sources.items():
        path = candidate / name
        assert path.resolve() == path and path.read_bytes() == (ROOT / source / name).read_bytes(), name
    old = load("voice_reference", ROOT / "bridge/openskydive_bridge")
    new = load("voice_native", candidate, STAGED_BRIDGE)
    assert not getattr(old.vd, "NATIVE_WINDOWS", False) and old.__name__ == old.enough_to_start.__module__
    assert new.vd.NATIVE_WINDOWS and new.enough_to_start is new.vd.enough_to_start
    new.vd.check_native()
    checked = 0
    for text in cases(old, shapes(old)):
        expected = old.enough_to_start(text)
        assert new.enough_to_start(text) is expected, (checked, ascii(text), expected)
        assert new.vd.hold(text) is old.vd.hold(text), ("hold", checked, ascii(text))
        checked += 1
    faults(new)
    print("Matched", checked, "early-start and hold decisions. Invalid text and unavailable DLL stay inactive.")


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Do not disable assertions")
    main()
