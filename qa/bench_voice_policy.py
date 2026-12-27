"""Offline Windows speech intent and number checks. One process per version."""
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
from qa.bench_speech import CLOSED, MARKER, PHASES, PROFILE, READY, RESULT, command, offline, require, trial

EXPECTED = {
    "intent": [("pause", ""), ("exit", ""), ("default", "not_voice_paused"),
               ("default", "quiet"), ("answer", ""), ("default", "local_differs"),
               ("resume", ""), ("queue", ""), ("default", "echo"), ("default", "not_grounded"),
               ("release", ""), ("nothing", "no_call")],
    "echo": [True, False, True, False, False],
    "numbers": [True, True, False, True, True, False, "I heard 001234, 1,500. Is that right?",
                "我听到的是两千，对吗？", "PAY 1450 TODAY", "PAY ONE HUNDRED", True, False],
    "hold": [True, False, True, False, True, False, True, 4, 2],
}


def contract():
    return dict(trace="spoken_intent", cases=sum(map(len, EXPECTED.values())),
                fingerprints={k: sha256(json.dumps(v).encode()).hexdigest() for k, v in EXPECTED.items()})


def scenarios(d, n):
    state = d.State
    running, card = state(running=True), state(running=True, card=True)
    turns = [
        (d.Heard("stop", "end task", "end task"), running),
        (d.Heard("stop", "end task", "end task"), state(running=True, voice_paused=True)),
        (d.Heard("resume", "continue", "continue"), state(running=True, other_paused=True)),
        (d.Heard("answer", "yes", "yes", "allow"), state(card=True, running=True, quiet=True)),
        (d.Heard("answer", "deny", "deny", "deny"), card),
        (d.Heard("answer", "allow", "allow", "allow", local="do not allow"), card),
        (d.Heard("resume", "继续", "繼續"), state(running=True, voice_paused=True)),
        (d.Heard("request", "page two hundred", "Open page 200"), running),
        (d.Heard("request", "start", "start"), state(running=True, echo=True)),
        (d.Heard("change", "200", "Use 2000"), running),
        (d.Heard(unsent_noise=True), running),
        (d.Heard(), state()),
    ]
    played = ["Please tell me its name or location", "请直接说出名字或位置", "繼續嗎？"]
    return {
        "intent": lambda: [d.decide(h, s) for h, s in turns],
        "echo": lambda: [d.echoes(a, b, played) for a, b in (
            ("名字和位置", ""), ("红色那个请直接说出名字或位置", ""), ("", "继续"),
            ("cancel this operation", "cancel"), ("这是我的新请求", "新的任务"))],
        "numbers": lambda: [
            n.needs_checking("change amount to 50"), n.numbers_conflict("account 001", "account 01"),
            n.numbers_conflict("amount 2000", "两千元"), n.quote_differs("12.50", "1250"),
            n.is_yes("yes please"), n.is_yes("okay"), n.read_back("account 001234 pay 1,500"),
            n.read_back("改成两千元"), n.in_digits("PAY ONE THOUSAND FOUR HUNDRED FIFTY TODAY"),
            n.in_digits("PAY ONE HUNDRED", True), n.ends_on_a_number("ADD ONE HUNDRED AND"),
            n.ends_on_a_number("ONE WAY")],
        "hold": lambda: [d.hold(t) for t in (
            "wait", "disappointed", "please hold on", "stopwatch", "暂停", "停车场在哪里", "停一下")]
            + [d.syllables("one two 三四"), d.syllables("don't stop")],
    }


def worker(native):
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and "PATH" not in os.environ
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    sys.addaudithook(offline)
    stage = ROOT / "src-tauri/target/release/bridge"
    sys.path[:0] = [str(stage), str(stage / "runtime/Lib/site-packages")]
    from openskydive_bridge import voice_decide as d, voice_numbers as n
    for module in (d, n):
        require(Path(module.__file__).resolve().parent == stage / "openskydive_bridge", "Wrong module")
        require(bool(getattr(module, "NATIVE_WINDOWS", False)) == native, "Wrong version")
    calls = scenarios(d, n)
    spec = contract()
    print(READY.decode(), flush=True)
    for phase, count in PHASES:
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times = {k: [] for k in calls}
        for _ in range(count):
            for key, run in calls.items():
                start = perf_counter_ns()
                values = run()
                times[key].append(perf_counter_ns() - start)
                require(values == EXPECTED[key], "Voice behavior changed")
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
    print(args.version, "warm median ns", {k: data["phases"]["warm"][k]["median"] for k in EXPECTED})


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        worker(sys.argv[2] == "rust")
    else:
        main()
