"""Compare offline synthetic spoken turns with the reviewed reference.

Run with Windows build Python -I -B -S. No voice backend or device is needed.
"""
import hashlib
import importlib
import itertools
import random
from pathlib import Path
import sys
from types import ModuleType

ROOT = Path(__file__).resolve().parents[1]
STAGE = ROOT / "src-tauri/target/release/bridge"
LIB = STAGE / "runtime/Lib/site-packages"


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O in local voice test")


def load(name, source):
    package = ModuleType(name)
    package.__path__ = [str(source)]
    sys.modules[name] = package
    return tuple(importlib.import_module(name + "." + m) for m in ("voice_decide", "voice_numbers"))


def check_state(old, new):
    cases = [
        (), (None, "", "", None, False, True), (None, "", "", None, False, False, True),
        ("stop", "quit", "QUIT"), ("stop", "quit", "don't quit"), ("pause",),
        ("request", "go", "GO!"), ("change", "go", "go"), ("change", "two", "2", None, True),
        ("answer", "yes", "yes", "allow"), ("answer", "yes", "yes", "deny"),
        ("answer", "yes", "yes", "Allow"), ("answer", "yes", "yes", None),
        ("answer", "yes", "yes", "allow", False, False, False, "no"),
        ("answer", "yes", "yes?", "allow"), ("answer", "yes", "not yes", "allow"),
        ("resume", "continue", "CONTINUE"), ("resume", "go on", "", None, False, False, False, "go on"),
        ("resume", "go on?", "", None, False, False, False, "go on"),
        ("resume", "繼續", "继续"), ("cancel_queued", "clear", "clear"),
        ("ack", "ok", "yes"), ("ack", "ok", "ok"), ("unclear",), ("chat",), ("",),
    ]
    pairs = [(old.Heard(*case), new.Heard(*case)) for case in cases]
    count = 0
    for bits in itertools.product((False, True), repeat=9):
        for paused in (None, True, False):
            s1 = old.State(*bits, paused)
            s2 = new.State(*bits, paused)
            for h1, h2 in pairs:
                assert old.decide(h1, s1) == new.decide(h2, s2), (count, h1, s1)
                count += 1
    print("Matched actions and reasons for", count, "state and hearing pairs", flush=True)


def check_text(old, new, before, after):
    rng = random.Random(3571)
    samples = [
        "", "continue", "don't stop", "go on", "stop speaking please", "hold—on", "หยุด", "yes ไม่",
        "stop ไม่", "yes؟", "¿approve", "不可以", "取 消", "繼續", "退出吧", "I don't agree",
        "3.140", "two thousand five", "a hundred", "twenty-one", "one hundred and five", "one five",
        "1,250.45", "10000", "twentieth", "pay £12", "THREE HUNDRED AND", "HUNDRED",
        "pay 10,000.50 euros", "账号00123", "改成一千零五元", "yes", "ONE HUNDREDTH",
        "１２５ ٣๙", "नहीं", "go 1 to 30", "£3.40", "X\u0305", "O'NEIL", "STOP’S", "หนึ่ง",
        "零幺二两三", "one million five hundred", "a million and one", "ขอ 2 ครับ", "12€",
        "card 0012", "transfer -120.00", "页号一百二十", "一万二千零一", "自動繼續", "１２３４",
    ]
    joins = [" ", " ", " and ", "-", "", ".", " + ", "'s ", " ฿ ", "、", ",", '"', " × "]
    words = ["one", "two", "three", "nine", "eleven", "hundred", "zero", "oh", "forty", "thirty",
             "thousand", "million", "billion", "point", "and", "first", "sixth", "USD", "open"]
    texts = samples + [rng.choice(joins).join(rng.choices(samples, k=rng.randint(1, 5))) for _ in range(660)]
    texts.extend(" ".join(rng.choices(words, k=rng.randint(1, 9))) for _ in range(620))
    count = 0
    for i, a in enumerate(texts):
        b = rng.choice(samples)
        c = a + rng.choice(joins) + b
        for l, r, method, args in (
            (old, new, "hold", (a,)), (old, new, "syllables", (a,)), (old, new, "grounded", (a, c)),
            (old, new, "whole", (a, b)), (old, new, "echoes", (a, "", (b, "go on"))),
            (before, after, "needs_checking", (a,)), (before, after, "read_back", (a,)),
            (before, after, "heard_once", (a,)), (before, after, "numbers_conflict", (a, b, c)),
            (before, after, "quote_differs", (a, c)), (before, after, "to_compare", (a,)),
            (before, after, "in_digits", (a.upper(), False)), (before, after, "in_digits", (a.upper(), True)),
            (before, after, "ends_on_a_number", (a.upper(),)), (before, after, "is_yes", (a,)),
        ):
            ref = getattr(l, method)(*args)
            result = getattr(r, method)(*args)
            assert result == ref, (i, method, args, ref, result)
            count += 1
    print("Matched", count, "text and number comparisons", flush=True)


def check_faults(d, n):
    assert not n.numbers_conflict("转账号10.00", "金额10")
    assert not n.numbers_conflict("accountransfer 10.00", "account 10.00")
    for unsupported in ("yes\0no", "y" * 65537, "\ud800", "ก" * 22000):
        assert not n.is_yes(unsupported)
        assert d.syllables(unsupported) < 0
        assert n.numbers_conflict("1", unsupported)
        assert not d.grounded("yes", unsupported)
        assert d.echoes(unsupported, "", [])
        assert d.decide(d.Heard("answer", "yes", unsupported, "allow"), d.State(card=True))[0] == d.DEFAULT
        assert d.decide(d.Heard("stop", "yes", unsupported), d.State(running=True))[0] == d.PAUSE
    assert not n.is_yes("yes ไม่")
    assert not n.is_yes("yes؟")
    assert d.echoes("a" * 2000, "", ["b" * 2000])
    assert d.echoes("one", "", ["two"] * 520)
    good = d.Heard("answer", "繼續", "继续", "allow")
    assert d.decide(good, d.State(card=True))[0] == d.ANSWER
    # U+346E maps to an extension character requiring four UTF-8 bytes.
    # The input fits, but the converted form exceeds the 64 KiB budget.
    overflow = "㑮" * (65536 // 4 + 1)
    assert d.decide(d.Heard("answer", "確認", overflow, "allow"), d.State(card=True))[0] == d.DEFAULT
    assert d.echoes(overflow, "", [])
    original = n._api
    try:
        def unavailable():
            raise OSError("Unavailable policy DLL")
        n._api = unavailable
        assert d.decide(good, d.State(card=True))[0] == d.DEFAULT
        assert not d.whole("繼續", "继续")
        assert d.echoes("繼續", "", ["继续"])
    finally:
        n._api = original
    print("Malformed and oversized input, failed conversion and echo budget checks passed")


def check_conversion(n):
    # OpenCC belongs only to the reference checkout. Load its exact t2s
    # file, independent of the current working directory.
    dev = ROOT / "bridge/.venv/Lib/site-packages"
    sys.path.insert(0, str(dev))
    try:
        import opencc
    finally:
        sys.path.pop(0)
    assert Path(opencc.__file__).resolve() == dev / "opencc/__init__.py"
    assert opencc.__version__ == "1.4.2"
    reference = opencc.OpenCC(str(dev / "opencc/clib/share/opencc/t2s.json")).convert
    root = ROOT / "native/speech/t2s"
    samples = []
    for name, count in (("CJK_Compatibility_Ideographs", 1002), ("TSPhrases", 477),
                        ("TSCharactersExt", 895), ("TSCharacters", 4148)):
        rows = (root / (name + ".tsv")).read_text(encoding="utf-8").splitlines()
        keys = [line.split("\t")[0] for line in rows if not line.startswith("#")]
        assert len(keys) == count and keys == sorted(set(keys))
        samples.extend(keys)
    rng = random.Random(487219)
    corpus = samples + ["123", "หยุด", "續", "?", "豈", "乾坤", "𠉂", "不", "丽", "我", "一", "确认"]
    context = ["".join(rng.choices(corpus, k=rng.randrange(1, 20))) for _ in range(4096)]
    for i, text in enumerate(samples + context):
        assert n._query(16, (text,), text=True) == reference(text), ("Conversion mismatch", i, text)
    print("Matched OpenCC conversion for", len(samples), "dictionary entries and", len(context), "contexts")


def main():
    if sys.platform != "win32" or not (sys.flags.isolated and sys.flags.dont_write_bytecode
                                       and sys.flags.no_site and not sys.flags.optimize):
        sys.exit("Run with guarded Windows build Python -I -B -S")
    sys.addaudithook(offline)
    sys.path.insert(0, str(LIB))
    source = ROOT / "build/voice-policy/candidate" if sys.argv[1:] == ["--fixture"] else STAGE / "openskydive_bridge"
    for item in ("voice_decide.py", "voice_numbers.py", "speech_detect.py", "vayun_speech.dll"):
        file = source / item
        expected = ROOT / ("build/speech/release" if file.suffix == ".dll" else "bridge/windows") / item
        assert not file.is_symlink() and file.read_bytes() == expected.read_bytes()
    print("Speech DLL SHA-256", hashlib.sha256((source / "vayun_speech.dll").read_bytes()).hexdigest())
    new, after = load("native", source)
    assert new.NATIVE_WINDOWS and after.NATIVE_WINDOWS
    new.check_native()
    assert "opencc" not in sys.modules
    check_conversion(after)
    # Only the checkout reference uses the development wheel loaded above.
    old, before = load("reference", ROOT / "bridge/openskydive_bridge")
    check_state(old, new)
    check_text(old, new, before, after)
    check_faults(new, after)


if __name__ == "__main__":
    main()
