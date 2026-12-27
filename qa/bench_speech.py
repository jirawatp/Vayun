"""Offline Windows floor/energy benchmark. One staged Python worker per variant.

--reference uses the checkout, --rust uses _speech_native beside the staged DLL.
--layout uses the packaged adapter and checks both pinned DLLs once before ready.
Each trial creates and releases a detector, feeds the same 5.98 s of synthetic
mono PCM and reads the live flags. Timers exclude the correctness checks.
Launch and CPU counters include imports and checks. No microphone or model.
"""

import argparse
import asyncio
from hashlib import sha256
import json
from math import ceil
import os
from pathlib import Path
from statistics import median
import struct
import subprocess
import sys
import tempfile
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_local_visual import JobMismatch, check_job, elapsed, offline, require, worker_job
from qa.bench_private_drive import PROFILE, line

BUILD = ROOT / "build/speech"
MARKER = "VAYUN_BENCH_SPEECH"
READY = b"VAYUN_SPEECH_READY"
RESULT = b"VAYUN_SPEECH_RESULT "
CLOSED = b"VAYUN_SPEECH_CLOSED"
KINDS = ("floor", "energy")
PHASES = (("cold", 1), ("warm", 30))


def fixture():
    # A knock, a phrase with a gap, sustained noise, then a quiet syllable.
    levels = [(18, 8), (1, 5000), (4, 18), (8, 4500), (4, 0), (3, 3300),
              (32, 0), (170, 800), (30, 0), (3, 355), (26, 0)]
    return [struct.pack("<hh", level, -level) * 160 for count, level in levels for _ in range(count)]


def expected(kind, pcm):
    # The floor detector adapts on the 135th noise block and hears the last
    # syllable. Energy holds until silence and misses the quiet syllable.
    spans = [(23, 38, 32)]
    spans += [(70, 204, 25), (270, 273, 25)] if kind == "floor" else [(70, 240, 25)]
    flags = [(False, False, 0, 0.0)] * len(pcm)
    edges = []
    for begin, end, tail in spans:
        start = begin + 1
        stop = end + tail - 1
        edges.append((start, "start", begin * 20.0, b"".join(pcm[start - 14:start + 1])))
        edges.append((stop, "end", end * 20.0, b""))
        for i in range(start, stop):
            last = 31 if 31 <= i < 35 else min(i + 1, end)
            flags[i] = (True, last == i + 1, 32 if begin == 23 else 0, (last - begin) * 20 / 1000)
    return flags, edges


def fingerprint(flags, edges):
    events = [(i, kind, ms, len(audio), sha256(audio).hexdigest()) for i, kind, ms, audio in edges]
    payload = json.dumps([flags, events], separators=(",", ":"), allow_nan=False)
    return sha256(payload.encode("ascii")).hexdigest()


def replay(factory, pcm, native):
    flags, edges = [], []
    detector = factory()
    try:
        for i, block in enumerate(pcm):
            for edge in detector.feed(block):
                edges.append((i, edge.kind, edge.at_ms, edge.preroll))
            if i == 24:
                detector.continuation_blocks = 32
            flags.append((detector.speaking, detector.voiced_now, detector.continuation_blocks, detector.speech_s))
    finally:
        if native:
            detector.close()
    return flags, edges


def worker(dll, layout=None):
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get(MARKER) == "1" and "PATH" not in os.environ
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    sys.addaudithook(offline)
    if layout is not None:
        stage = ROOT / "src-tauri/target/release/bridge"
        package = stage / "openskydive_bridge"
        sys.path.insert(0, str(stage))
        from openskydive_bridge import speech_detect as module

        old = stage / "runtime/Lib/site-packages/sherpa_onnx"
        new = stage / "windows-speech"
        chosen, other = (old, new) if layout == "wheel" else (new, old)
        require(layout in ("wheel", "detached") and not os.path.lexists(other)
                and module._API == chosen / "lib/sherpa-onnx-c-api.dll"
                and Path(module.__file__).resolve() == package / "speech_detect.py"
                and module._native.cache_info().misses == 0, "Unexpected packaged speech layout")
        module.check_native()
        factories = {kind: module.detector(kind) for kind in KINDS}
    elif dll is None:
        package = ROOT / "bridge/openskydive_bridge"
        sys.path.insert(0, str(package.parent))
        from openskydive_bridge import speech_detect as module

        factories = dict(floor=module.FloorDetector, energy=module.SpeechDetector)
    else:
        package = dll.parent
        sys.path.insert(0, str(package.parent))
        from openskydive_bridge import _speech_native as module

        factories = {kind: module.detector(kind) for kind in KINDS}
    require(Path(module.__file__).resolve().parent == package, "Unexpected detector source")
    pcm = fixture()
    targets = {kind: expected(kind, pcm) for kind in KINDS}
    print(READY.decode(), flush=True)
    for phase, count in PHASES:
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times = {kind: [] for kind in KINDS}
        signatures = {}
        for _ in range(count):
            for kind in KINDS:
                start = perf_counter_ns()
                trace = replay(factories[kind], pcm, dll is not None or layout is not None)
                times[kind].append(perf_counter_ns() - start)
                require(trace == targets[kind], "Changed speech trace")
                if kind not in signatures:
                    signatures[kind] = fingerprint(*trace)
                del trace
        data = dict(phase=phase, ns=times, fingerprints=signatures)
        print(RESULT.decode() + json.dumps(data, separators=(",", ":")), flush=True)
    require(sys.stdin.readline(16) == "quit\n" and not sys.stdin.read(1), "Unexpected teardown")
    print(CLOSED.decode(), flush=True)


def command(home, rust):
    exe = ROOT / "src-tauri/target/release/bridge/runtime/python.exe"
    require(exe.is_file() and not exe.is_symlink(), "Expected the staged Windows interpreter")
    argv = [str(exe), "-I", "-B", "-S", str(Path(__file__).resolve()), "--worker"]
    if rust is not None:
        require(rust.is_absolute() and rust.is_file() and not rust.is_symlink()
                and rust.name == "vayun_speech.dll" and rust.parent.name == "openskydive_bridge"
                and (rust.parent / "_speech_native.py").is_file(), "Expected a staged speech DLL and adapter")
        argv.append(str(rust.resolve(strict=True)))
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BRIDGE_DIR=str(home / "absent"))
    env[MARKER] = "1"
    return env, argv


def timings(raw, phase, count, signatures):
    require(raw.startswith(RESULT), "Missing result")
    data = json.loads(raw[len(RESULT):])
    require(type(data) is dict and data.keys() == {"phase", "ns", "fingerprints"}
            and data["phase"] == phase and data["fingerprints"] == signatures
            and type(data["ns"]) is dict and data["ns"].keys() == signatures.keys(), "Unexpected result")
    result = {}
    for kind, samples in data["ns"].items():
        require(type(samples) is list and len(samples) == count
                and all(type(t) is int and 0 < t < 20_000_000_000 for t in samples), "Invalid timing")
        result[kind] = dict(samples=samples, median=median(samples), p95=sorted(samples)[ceil(.95 * count) - 1])
    return result


def layout_command(home, layout):
    env, argv = command(home, None)
    argv.extend(["--layout", layout])
    return env, argv


def audio_contract():
    pcm = fixture()
    signatures = {kind: fingerprint(*expected(kind, pcm)) for kind in KINDS}
    return dict(trace="speech_pcm", blocks=len(pcm), pcm_sha256=sha256(b"".join(pcm)).hexdigest(),
                fingerprints=signatures)


async def exercise(process, launch, sample, read_job, contract):
    stream = process.stdout
    require(await line(stream) == READY, "Missing worker greeting")
    ready = elapsed(launch)
    spec = contract()
    signatures = spec["fingerprints"]
    roots = {process.pid: None}
    phases, snapshots = {}, {}
    previous = 0
    for phase, count in PHASES:
        start = perf_counter_ns()
        process.stdin.write((phase + "\n").encode())
        await process.stdin.drain()
        raw = await line(stream)
        wall = elapsed(start)
        if phase == "cold":
            first_trial = elapsed(launch)
        stats, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + stats["console"] and stats["python"] == 1
                and not any(stats[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected process tree")
        require(not phases or roots == ids, "Worker changed")
        await check_job(read_job, stats["console"])
        roots.update(ids)
        require(stats["cpu_ms"] >= previous, "Invalid CPU counter")
        phases[phase] = dict(wall_ms=wall, cpu_ms=stats["cpu_ms"] - previous,
                             **timings(raw, phase, count, signatures))
        snapshots[phase] = stats
        previous = stats["cpu_ms"]

    start = perf_counter_ns()
    process.stdin.write(b"quit\n")
    await process.stdin.drain()
    process.stdin.close()
    require(await line(stream) == CLOSED and not await stream.read(1), "Unexpected teardown")
    require(await process.wait() == 0, "Unexpected worker exit")
    await check_job(read_job, snapshots["warm"]["console"], finished=True)
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker or child survived shutdown")
    return dict(**spec, ready_ms=ready, launch_through_first_trial_ms=first_trial,
                phases=phases, snapshots=snapshots, close_ms=close_ms, leftover_processes=0)


async def trial(rust, sample, launch_worker=command, contract=audio_contract):
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = launch_worker(home, rust)
        read_job = worker_job()
        start = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=4096)
        created = elapsed(start)
        try:
            async with asyncio.timeout(20):
                report = await exercise(process, start, sample, read_job, contract)
            require(not any(home.iterdir()), "Unexpected worker files")
            return dict(process_create_ms=created, **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--reference", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="DLL")
    choice.add_argument("--layout", choices=("wheel", "detached"))
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(parents=True, exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    variant = args.layout or ("reference" if args.reference else "rust")
    data = asyncio.run(trial(args.layout, sample, layout_command) if args.layout else trial(args.rust, sample))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    warm = data["phases"]["warm"]
    print(variant, "warm median ns", {kind: warm[kind]["median"] for kind in KINDS})


if __name__ == "__main__":
    try:
        if len(sys.argv) == 4 and sys.argv[1:3] == ["--worker", "--layout"]:
            worker(None, sys.argv[3])
        elif len(sys.argv) in (2, 3) and sys.argv[1] == "--worker":
            worker(Path(sys.argv[2]) if len(sys.argv) == 3 else None)
        else:
            main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        sys.exit("Offline speech benchmark failed.")
