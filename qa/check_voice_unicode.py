"""Check bounded Rust voice normalization against CPython 3.12, offline.

Run the guarded Windows development interpreter with -I -B -S. Use the
release speech library, or --staged to verify the identical packaged copy.
No recognition models, recorded speech, settings or credentials are used.
"""
import ctypes as c
from hashlib import sha256
from pathlib import Path
import random
import sys
import unicodedata as ucd

ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / "build/speech/release/vayun_speech.dll"
STAGED = ROOT / "src-tauri/target/release/bridge/openskydive_bridge/vayun_speech.dll"
LIMIT = 65536


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O in voice normalization test")


class Native:
    def __init__(self, library):
        assert library.resolve() == library and library.read_bytes() == RELEASE.read_bytes()
        print("Speech DLL SHA-256", sha256(library.read_bytes()).hexdigest(), flush=True)
        dll = c.CDLL(str(library), winmode=0x800)
        self.query = dll.vayun_voice_normalize
        self.query.argtypes = (c.c_char_p, c.c_size_t, c.c_void_p, c.c_size_t)
        self.query.restype = c.c_int32
        self.out = c.create_string_buffer(LIMIT)

    def __call__(self, text):
        payload = text.encode("utf-8")
        result = self.query(payload, len(payload), self.out, LIMIT)
        assert 0 <= result <= LIMIT, ("Unexpected rejection", len(payload))
        return self.out[:result].decode("utf-8")


def compare(native, values):
    count = 0
    parts = []

    def flush():
        # U+0001 is an inert starter. It keeps cases independent without
        # creating a million separate ctypes calls or processes.
        expected = "\x01".join(ucd.normalize("NFKC", s).casefold() for s in parts)
        actual = native("\x01".join(parts))
        if actual != expected:
            for item in parts:
                if native(item) != ucd.normalize("NFKC", item).casefold():
                    raise AssertionError(("Unicode discrepancy", ascii(item)))
            raise AssertionError("Unexpected normalization across case boundaries")
        parts.clear()

    for value in values:
        parts.append(value)
        count += 1
        if len(parts) == 256:
            flush()
    if parts:
        flush()
    return count


def scalars():
    # The voice wire rejects NUL as a field terminator. Surrogates cannot
    # occur in valid UTF-8. Check those rejections separately below.
    for point in range(1, 0x110000):
        if not 0xD800 <= point <= 0xDFFF:
            yield chr(point)


def compositions(marks):
    for char in scalars():
        decomp = ucd.normalize("NFKD", char)
        if decomp != char:
            yield decomp
        if ucd.combining(char):
            marks.append(char)
        canonical = ucd.decomposition(char)
        if canonical and not canonical.startswith("<"):
            codes = canonical.split()
            if len(codes) == 2:
                a, b = (chr(int(x, 16)) for x in codes)
                # Include exclusions, sequential compositions and blockers.
                yield a + b
                yield a + "\u0305" + b
                yield a + "\u0315" + b
        if 0xAC00 <= ord(char) < 0xAC00 + 11172:
            if len(decomp) == 3:
                yield ucd.normalize("NFC", decomp[:2]) + decomp[2]
            yield char + "\u11a7"


def contexts(marks):
    rng = random.Random(1596128)
    heads = ["A", "a", "İ", "Σ", "ß", "K", "①", "㍿", "ﬓ", "Ａ", "ก", "ข", "م", "क", "中",
             "ᄀ", "ᅡ", "ᆨ", "가", "เ", "", "น้ำ", "棄", "ᾠ", "🇹🇭", "\U0001e030"]
    common = ["\u0300", "\u0301", "\u0308", "\u030a", "\u0345", "\u0315", "\u05b1", "\u0e49"]
    for mark in marks:
        yield mark + "A" + mark + "\u0301"
        yield "A" + "\u0315" + mark + "\u030a"
    for _ in range(4096):
        runs = []
        for _ in range(rng.randrange(1, 4)):
            runs.append(rng.choice(heads))
            runs.extend(rng.choices(marks if rng.getrandbits(1) else common, k=rng.randrange(9)))
        yield "".join(runs)


def limits(native):
    for text in ("", "ALLOW", "ยืนยันหรือไม่", "ﬃＡß", "Ａ" * LIMIT, "\U0001d400" * LIMIT):
        assert native(text) == ucd.normalize("NFKC", text).casefold()
    # Do not ask the reference runtime to perform a long adversarial sort.
    assert native("\u0315\u0300" * 16000) == "\u0300" * 16000 + "\u0315" * 16000
    for payload, capacity in [
        (b"yes\0no", LIMIT), (b"\0", LIMIT), (b"\x80", LIMIT), (b"\xed\xa0\x80", LIMIT),
        (b"\xc0\x80", LIMIT), (b"\xf4\x90\x80\x80", LIMIT), (b"yes", 2),
        (b"a" * (LIMIT + 1), LIMIT), (("Ａ" * (LIMIT + 1)).encode(), LIMIT),
        (("\ufdfa" * 4096).encode(), LIMIT), (b"yes", LIMIT + 1),
    ]:
        native.out.raw = b"\x55" * LIMIT
        assert native.query(payload, len(payload), native.out, capacity) == -1
        assert native.out.raw == b"\x55" * LIMIT


def main():
    if (sys.platform != "win32" or sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 12)
            or ucd.unidata_version != "15.0.0" or sys.argv[1:] not in ([], ["--staged"])
            or not (sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode)
            or sys.flags.optimize):
        sys.exit("Expected guarded Windows CPython 3.12 -I -B -S and optional --staged")
    sys.addaudithook(offline)
    native = Native(STAGED if sys.argv[1:] else RELEASE)
    counts = compare(native, scalars())
    assert counts == 0x110000 - 2048 - 1
    print("Matched", counts, "non-NUL Unicode scalars", flush=True)
    marks = []
    print("Matched", compare(native, compositions(marks)), "decompositions and compositions", flush=True)
    print("Matched", compare(native, contexts(marks)), "combining and multilingual contexts", flush=True)
    limits(native)
    print("Input, expansion, malformed UTF-8 and atomic output checks passed")


if __name__ == "__main__":
    main()
