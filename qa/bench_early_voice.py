"""One isolated Windows host per build, no audio, providers, keys or UI."""
import argparse
import asyncio
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
from time import perf_counter_ns

ROOT = next(p for p in Path(__file__).resolve().parents if (p / "qa/bench_speech.py").is_file())
sys.path.insert(0, str(ROOT))
from qa.bench_speech import CLOSED, MARKER, PHASES, PROFILE, READY, RESULT, command, offline, require, trial

CASES = {
    "threshold": [
        ("", False), ("open the", False), ("Open Calculator and", True), ("打开", False),
        ("打开计算器", True), ("打开 Calculator", True), ("打 Calculator", False),
        ("open Calc 打", True), ("open 3 4", False), ("I need to", True),
    ],
    "controls": [
        ("stop", False), ("stop one two", False), ("wait wait wait", False),
        ("wait one two three four", True), ("open hold on", False), ("请停一下", False),
        ("嗯嗯嗯嗯", False), ("um UH mhm huh", False), ("abc def stop now", False),
        ("uh open Calculator", False), ("嗯嗯打开", False), ("waitress word now", True),
    ],
    "unicode": [
        ("ＯＰＥＮ ① ②", False), ("a ΐb", False), ("a ΐb c", True), ("a İb", True),
        ("a \u0345b", False), ("a b'c", False), ("a b’c", True), ("a b'c'd", True),
        ("ก ข ค", True), ("ガガガガ", True), ("가나다라", True), ("ＨＭ ○ oh huh", False),
    ],
}


def contract():
    return dict(trace="early_voice", cases=sum(map(len, CASES.values())),
                fingerprints={k: sha256(json.dumps(pairs).encode()).hexdigest() for k, pairs in CASES.items()})


def worker(native):
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and "PATH" not in os.environ
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    sys.addaudithook(offline)
    stage = ROOT / "src-tauri/target/release/bridge"
    sys.path[:0] = [str(stage), str(stage / "runtime/Lib/site-packages")]
    from openskydive_bridge import live_voice, speech_detect, voice_decide

    for module in (live_voice, voice_decide, speech_detect):
        require(Path(module.__file__).resolve().parent == stage / "openskydive_bridge", "Unexpected worker source")
    method = live_voice.enough_to_start
    require(voice_decide.NATIVE_WINDOWS and live_voice.vd is voice_decide
            and (method is getattr(voice_decide, "enough_to_start", None)) == native
            and hasattr(voice_decide, "enough_to_start") == native, "Incorrect early speech profile")
    require(speech_detect._native.cache_info().misses == 0, "Speech was already running")
    spec = contract()
    print(READY.decode(), flush=True)
    for phase, count in PHASES:
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times = {k: [] for k in CASES}
        for _ in range(count):
            for key, pairs in CASES.items():
                start = perf_counter_ns()
                values = [method(text) for text, _ in pairs]
                times[key].append(perf_counter_ns() - start)
                require(all(answer is expected for answer, (_, expected) in zip(values, pairs, strict=True)),
                        "Changed early speech decision")
        require(speech_detect._native.cache_info().misses == 1
                and speech_detect._native().vayun_voice_policy_abi() == 3, "Expected one v3 worker")
        data = dict(phase=phase, ns=times, fingerprints=spec["fingerprints"])
        print(RESULT.decode() + json.dumps(data, separators=(",", ":")), flush=True)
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
    print(args.version, "warm median ns", {k: data["phases"]["warm"][k]["median"] for k in CASES})


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        worker(sys.argv[2] == "rust")
    else:
        main()
