"""Measure the staged Windows voice ledger with synthetic charges and clocks.

Use one isolated worker per build. No real ledger, microphone, model or API.
The timers include ledger construction and re-opening, excluding file cleanup.
"""
import argparse
import asyncio
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_speech import BUILD, CLOSED, MARKER, PHASES, PROFILE, READY, RESULT, command, offline, require, trial

STAGE = ROOT / "src-tauri/target/release/bridge"
# Binary fractions keep cap equality and fingerprints independent of rounding.
EXPECTED = {
    "memory": [0.5, True, False, 0.625, 0.125, 0.625, 0.5625, 0.0, 0.0],
    "disk": [0.4375, 0.25, 0.4375, 0.375, 0.25],
    "reserve": [True, True, False, 0.375, 0.25, False, True, 0.0625, 0.0625],
}


def digest(trace):
    return sha256(json.dumps(trace, allow_nan=False).encode("ascii")).hexdigest()


def contract():
    return dict(trace="voice_budget", cases=sum(map(len, EXPECTED.values())),
                fingerprints={key: digest(trace) for key, trace in EXPECTED.items()})


def replay(ledger, kind, path):
    seconds = 0

    def open_ledger():
        # The wall clock goes backwards within the same synthetic boot.
        return ledger(path, wall=lambda: 1_700_000_000.0 - seconds, mono=lambda: 1000.0 + seconds)

    first = open_ledger()
    if kind == "memory":
        for seconds in range(8):
            first.add(0.0625)
        trace = [first.hour(), first.reserve(0.125, 0.625), first.reserve(0.0625, 0.625),
                 first.hour(), first.last()]
        for seconds in (3600, 3601, 3608):
            trace.append(float(first.hour()))
        return trace + [float(first.last())]

    other = open_ledger()
    if kind == "disk":
        for seconds, charge in [(0, 0.0625), (30, 0.125), (60, 0.25)]:
            first.add(charge)
        trace = [other.hour(), other.last()]
        seconds = 3600
        trace.append(open_ledger().hour())
        seconds = 3601
        return trace + [first.hour(), first.last()]

    # Two independent ledgers share one cap. Check the persisted reservation
    # through a fresh instance before and after the one-hour boundary.
    trace = [first.reserve(0.125, 0.375), other.reserve(0.25, 0.375), first.reserve(0.0625, 0.375)]
    reopened = open_ledger()
    trace.extend([reopened.hour(), reopened.last()])
    seconds = 3600
    trace.append(reopened.reserve(0.0625, 0.375))
    seconds = 3601
    return trace + [first.reserve(0.0625, 0.375), open_ledger().hour(), other.last()]


def worker(version):
    home = Path.cwd()
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and "PATH" not in os.environ
            and all(os.environ.get(k) == str(home) for k in PROFILE)
            and home.parent == BUILD and not any(home.iterdir()), "Use the isolated runner")
    sys.addaudithook(offline)
    sys.path[:0] = [str(STAGE), str(STAGE / "runtime/Lib/site-packages")]
    from openskydive_bridge import live_voice, speech_detect

    for module in (live_voice, speech_detect):
        require(Path(module.__file__).resolve().parent == STAGE / "openskydive_bridge", "Wrong package")
    owner = {"reference": live_voice, "rust": speech_detect}[version]
    require(live_voice.Ledger.__module__ == owner.__name__, "Unexpected ledger implementation")
    print(READY.decode(), flush=True)
    for phase, count in PHASES:
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times, signatures = {key: [] for key in EXPECTED}, {}
        for index in range(count):
            for key, expected in EXPECTED.items():
                path = None if key == "memory" else home / f"{phase}-{index}-{key}.jsonl"
                start = perf_counter_ns()
                trace = replay(live_voice.Ledger, key, path)
                times[key].append(perf_counter_ns() - start)
                require(trace == expected and digest(trace) == digest(expected), "Unexpected budget result")
                if key not in signatures:
                    signatures[key] = digest(trace)
                if path is not None:
                    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size < 4096,
                            "Missing or unexpected synthetic ledger")
                    path.unlink()
        result = dict(phase=phase, ns=times, fingerprints=signatures)
        print(RESULT.decode() + json.dumps(result, separators=(",", ":")), flush=True)
    require(sys.stdin.readline(16) == "quit\n" and not sys.stdin.read(1), "Unexpected teardown")
    print(CLOSED.decode(), flush=True)


def launch(home, version):
    env, args = command(home, None)
    args[4:] = [str(Path(__file__).resolve()), "--worker", version]
    return env, args


def main():
    from qa.bench_mcp_handoff import sample

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("version", choices=["reference", "rust"])
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    require(sys.platform == "win32" and args.out.parent.is_dir() and args.out.suffix == ".json"
            and not os.path.lexists(args.out), "Expected a new Windows report")
    data = asyncio.run(trial(args.version, sample, launch, contract))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=args.version, **data), output, indent=2)
        output.write("\n")
    print(args.version, "warm median ns", {key: data["phases"]["warm"][key]["median"] for key in EXPECTED})


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        worker(sys.argv[2])
    else:
        main()
