"""Compare packaged Windows voice playback and interruption using synthetic PCM."""
import argparse
import asyncio
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import sys
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_speech import CLOSED, MARKER, PHASES, PROFILE, READY, RESULT, command, offline, require, trial

STAGE = ROOT / "src-tauri/target/release/bridge"
# At 24 kHz one playout packet carries 200 ms of samples. Include negative
# remainders and -32768 to distinguish floor from truncation and overflow.
SAMPLES = (-32768, -1025, -129, -128, -65, -64, -63, -1, 0, 1, 63, 64, 65, 128, 129, 32767)


def packet(divisor):
    return struct.pack("<16h", *(s // divisor for s in SAMPLES)) * 300


LOUD = packet(1)
QUIET = bytes(9600)
SMALL = struct.pack("<h", -1023) * 320
PEAKS = (0, 654, -655, 1304, -1305, -32768)
MIC = [b"\xff\x7f" * 320 + struct.pack("<h", x) * 320 for x in PEAKS] * 10
WORDS = (("", 0.04, False), ("mm", 0.12, True), ("", 0.1, True), ("", 0.11, True),
         ("wait", 0.1, False), ("继续", 0.599, False), ("OK", 0.6, False), ("pause", 0.59, True))
DECISIONS = [False, False, False, True, True, False, True, True] * 6
EXPECTED = {
    "duck": [packet(64), packet(8)] * 8,
    "quiet": [QUIET] * 16,
    "level": [(float(abs(v)), abs(v) >= 655, abs(v) >= 1305) for v in PEAKS] * 10,
    "preview": DECISIONS,
}


def digest(trace):
    if isinstance(trace[0], bytes):
        return sha256(b"".join(trace)).hexdigest()
    return sha256(json.dumps(trace).encode("ascii")).hexdigest()


def contract():
    return dict(trace="playback", cases=sum(map(len, EXPECTED.values())),
                fingerprints={key: digest(trace) for key, trace in EXPECTED.items()})


def scenarios(driver, frame_level, preview):
    def duck():
        o = driver.Overlap()
        o.playback(LOUD, 10.0)
        o.start(10.01, 7)
        result = []
        for i in range(16):
            o.pending_words = not i % 2
            result.append(o.playback(LOUD, 10.02))
        return result

    def quiet():
        o = driver.Overlap()
        return [o.playback(QUIET, 1.0) for _ in range(16)]

    def interrupt():
        result = []
        o = driver.Overlap()
        for _ in range(6):
            for text, duration, final in WORDS:
                o.reset()
                o.until = 10.0
                o.start(9.0)
                cut = preview(o, SMALL, text, duration, True)
                if not cut and final:
                    cut = preview(o, SMALL, text, duration, False)
                result.append(cut)
        return result

    return dict(duck=duck, quiet=quiet, level=lambda: [frame_level(pcm) for pcm in MIC], preview=interrupt)


def load(native):
    sys.path[:0] = [str(STAGE), str(STAGE / "runtime/Lib/site-packages")]
    from openskydive_bridge import speech_detect as sd

    directory = STAGE / "openskydive_bridge"
    require(Path(sd.__file__).resolve().parent == directory, "Wrong speech module")
    if native:
        require(not (directory / "voice_overlap.py").exists(), "Stale playout module")
        return scenarios(sd, sd.frame_level, sd.Overlap.preview)
    from openskydive_bridge import voice_overlap as old
    require(Path(old.__file__).resolve().parent == directory, "Wrong reference")

    def level(pcm):
        rms = sd._rms(pcm[-sd.BLOCK_BYTES:]) if pcm else 0
        return rms, rms >= 655, rms >= 1305

    def preview(o, pcm, text, speech_s, speaking):
        # An already audible reply, no speculative reply outstanding.
        if speaking:
            if not o.checking:
                return False
            o.observe(pcm, text, speech_s)
            return not old.possible_ack(text, speech_s)
        if not o.checking or old.possible_ack(text, speech_s, final=True) or (o.faint and not text):
            o.checking = False
            return False
        return True

    return scenarios(old, level, preview)


def worker(native):
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and "PATH" not in os.environ
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    sys.addaudithook(offline)
    calls = load(native)
    print(READY.decode(), flush=True)
    for phase, count in PHASES:
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times, signatures = {key: [] for key in calls}, {}
        for _ in range(count):
            for key, run in calls.items():
                start = perf_counter_ns()
                trace = run()
                times[key].append(perf_counter_ns() - start)
                require(trace == EXPECTED[key], "Unexpected playback or interruption")
                if key not in signatures:
                    signatures[key] = digest(trace)
                del trace
        result = dict(phase=phase, ns=times, fingerprints=signatures)
        print(RESULT.decode() + json.dumps(result, separators=(",", ":")), flush=True)
    require(sys.stdin.readline(16) == "quit\n" and not sys.stdin.read(1), "Unexpected teardown")
    print(CLOSED.decode(), flush=True)


def launch(home, native):
    env, args = command(home, None)
    args[4:] = [str(Path(__file__).resolve()), "--worker", "rust" if native else "reference"]
    return env, args


def main():
    from qa.bench_mcp_handoff import sample

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("version", choices=["reference", "rust"])
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    require(sys.platform == "win32" and args.out.suffix == ".json" and not args.out.exists(), "Expected new report")
    data = asyncio.run(trial(args.version == "rust", sample, launch, contract))
    with args.out.open("x", encoding="utf-8") as f:
        json.dump(dict(variant=args.version, **data), f, indent=2)
        f.write("\n")
    print(args.version, "warm median ns", {k: data["phases"]["warm"][k]["median"] for k in EXPECTED})


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        worker(sys.argv[2] == "rust")
    else:
        main()
