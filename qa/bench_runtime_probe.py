"""Offline Windows runtime checks. Run one variant per launch before restaging.

The Windows app ships no interpreter now, so this measures an older package
that is still staged. --reference runs the old staged doctor without --ping.
--full checks the modules that qa/windows-python-modules.json lists, staged in a temporary directory. --status only reports local capabilities. Warm samples
reuse the same interpreter and import cache, unlike fresh desktop probes.
"""

from contextlib import redirect_stdout
import importlib
import io
import json
import os
from pathlib import Path
import sys
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_local_visual import BUILD, check_job, elapsed, require, worker_job

STAGED = ROOT / "src-tauri/target/release/bridge"
PYTHON = STAGED / "runtime/python.exe"
SCOPES = {"reference": "imports", "full": "imports", "status": "local"}
WARM = 5


def source(variant):
    require(variant in SCOPES, "Unknown probe")
    old = variant == "reference"
    base = STAGED if old else ROOT / "bridge"
    path = base / "openskydive_bridge" / ("doctor.py" if old else "runtime_probe.py")
    require(path.is_file() and not path.is_symlink(), "Missing probe")
    if old:
        require(b"def runtime_problem(" in path.read_bytes() and not path.with_name("runtime_probe.py").exists(),
                "Need the previous staged doctor")
    return path


def stage_candidate(home):
    import shutil

    resources = json.loads((ROOT / "qa/windows-python-modules.json").read_text("utf-8"))["bundle"]["resources"]
    prefix = "bridge/openskydive_bridge/"
    dest = home / "openskydive_bridge"
    dest.mkdir()
    # Shared by every platform via tauri.conf.json.
    catalog = ROOT / prefix / "providers.json"
    require(catalog.is_file() and not catalog.is_symlink(), "Missing catalogue")
    shutil.copyfile(catalog, dest / catalog.name)
    adapters = {"pixels.py", "same_control.py"}
    speech = {"speech_detect.py", "local_words.py", "voice_decide.py", "voice_numbers.py"}
    for key, target in resources.items():
        if not isinstance(target, str) or not target.startswith(prefix):
            continue
        name = target[len(prefix):]
        source = "bridge/windows/" + name if name in adapters | speech else target
        require(name.endswith(".py") and name[:-3].isidentifier() and key == "../" + source
                and name not in {"appearance.py", "color_block.py", "region_guard.py", "voice_overlap.py", "voice_ledger.py"},
                "Bad module in Windows manifest")
        src = ROOT / source
        require(src.is_file() and not src.is_symlink(), "Missing source")
        shutil.copyfile(src, dest / name)
    if any((dest / name).is_file() for name in speech):
        require(all((dest / name).is_file() for name in speech), "Incomplete Windows speech adapters")
        dll = ROOT / "build/speech/release/vayun_speech.dll"
        require(dll.is_file() and not dll.is_symlink(), "Build the Windows speech library first")
        shutil.copyfile(dll, dest / dll.name)
    vision = adapters | {"pixel_types.py"}
    if any((dest / name).is_file() for name in vision):
        require(all((dest / name).is_file() for name in vision), "Incomplete Windows vision adapters")
        dll = ROOT / "build/vision/release/vayun_vision.dll"
        require(dll.is_file() and not dll.is_symlink(), "Build the Windows vision library first")
        shutil.copyfile(dll, dest / dll.name)
    require((dest / "runtime_probe.py").is_file() and (dest / "__init__.py").is_file()
            and not (dest / "doctor.py").exists(), "Wrong Windows manifest")


def environment(home, variant):
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "VAYUN_HOME"), str(home)))
    env.update(VAYUN_LOCATE="off", VAYUN_BACKGROUND_INPUT="0", HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1",
               OTEL_SDK_DISABLED="true", OMP_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1")
    if variant == "reference":
        env.update(VAYUN_PROVIDER="ollama", VAYUN_MODEL="offline-check")
    return env


def command(home, variant):
    source(variant)
    require(PYTHON.is_file() and not PYTHON.is_symlink(), "Missing staged Python")
    return environment(home, variant), [str(PYTHON), "-B", "-s", "-E", "-P", str(Path(__file__).resolve()),
                                        "--worker", variant]


def offline(event, args):
    if event.startswith(("socket.connect", "socket.send", "socket.bind", "socket.getaddrinfo", "socket.gethostby",
                         "socket.getnameinfo", "urllib.Request", "http.client.", "subprocess.", "os.exec",
                         "os.spawn", "os.startfile")) or event == "os.system":
        raise PermissionError("Offline benchmark")


def validate(variant, line):
    def unique(pairs):
        require(len(pairs) == len(dict(pairs)), "Duplicate field")
        return dict(pairs)

    expected = dict(runtime=None, local_model=dict(agent=True, locate=False, watch_and_click=False,
                                                 reason="turned off with VAYUN_LOCATE", stream=None))
    if variant == "reference":
        expected.update(model=None, ping=None)
    else:
        expected.update(scope=SCOPES[variant])
    actual = json.loads(line, object_pairs_hook=unique)
    require(json.dumps(actual, sort_keys=True) == json.dumps(expected, sort_keys=True), "Unexpected probe result")


def worker(variant):
    require(sys.platform == "win32" and Path(sys.executable) == PYTHON and sys.flags.safe_path
            and sys.flags.dont_write_bytecode and sys.flags.no_user_site and sys.flags.ignore_environment
            and Path.cwd().parent == BUILD and dict(os.environ) == environment(Path.cwd(), variant), "Use harness")
    path = source(variant)
    if variant != "reference":
        path = Path.cwd() / "openskydive_bridge" / path.name
        require(path.is_file() and not path.is_symlink(), "Missing staged candidate")
    sys.path.insert(0, str(path.parents[1]))
    sys.argv = [path.name] + (["--local-status"] if variant == "status" else [])
    sys.addaudithook(offline)
    with os.fdopen(os.dup(1), "w", encoding="ascii") as wire, open(os.devnull, "w") as sink:
        os.dup2(sink.fileno(), 1)
        os.dup2(sink.fileno(), 2)
        print("READY", file=wire, flush=True)
        for phase, count in (("cold", 1), ("warm", WARM)):
            require(sys.stdin.readline(16) == phase + "\n", "Bad phase")
            times = []
            for _ in range(count):
                output = io.StringIO()
                start = perf_counter_ns()
                module = importlib.import_module("openskydive_bridge." + path.stem)
                with redirect_stdout(output):
                    code = module.main()
                times.append(perf_counter_ns() - start)
                require(Path(module.__file__) == path, "Unexpected module")
                require(code is None if variant == "reference" else type(code) is int and code == 0, "Probe failed")
                require(("openjiuwen" in sys.modules) == (variant != "status"), "Unexpected imports")
                validate(variant, output.getvalue())
            print(json.dumps(times), file=wire, flush=True)
        require(sys.stdin.readline(16) == "quit\n", "Bad shutdown")


async def exercise(process, launched, sample, read_job):
    require((await process.stdout.readline()).strip() == b"READY", "Missing greeting")
    ready_ms = elapsed(launched)
    roots = {process.pid: None}
    snapshots, timing, costs = {}, {}, {}
    for phase, count in (("cold", 1), ("warm", WARM)):
        start = perf_counter_ns()
        process.stdin.write((phase + "\n").encode())
        await process.stdin.drain()
        line = await process.stdout.readline()
        costs[phase] = elapsed(start)
        if phase == "cold":
            through_first = elapsed(launched)
        require(line, "Worker rejected probe")
        values = json.loads(line)
        require(type(values) is list and len(values) == count
                and all(type(t) is int and 0 < t < 180_000_000_000 for t in values), "Bad timings")
        timing[phase] = values
        totals, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + totals["console"] == totals["processes"]
                and totals["python"] == 1 and (phase == "cold" or ids == roots)
                and not any(totals[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected worker tree")
        await check_job(read_job, totals["console"])
        snapshots[phase] = totals
        roots.update(ids)
    start = perf_counter_ns()
    process.stdin.write(b"quit\n")
    await process.stdin.drain()
    process.stdin.close()
    require(await process.stdout.readline() == b"" and await process.wait() == 0, "Worker failed")
    await check_job(read_job, snapshots["warm"]["console"], finished=True)
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker survived shutdown")
    cold = snapshots["cold"]["cpu_ms"]
    warm = snapshots["warm"]["cpu_ms"] - cold
    require(cold >= 0 and warm >= 0, "Invalid CPU counter")
    return dict(ready_ms=ready_ms, launch_through_first_ms=through_first, round_trip_ms=costs, close_ms=close_ms,
                cold_ns=timing["cold"][0], warm_ns=timing["warm"], warm_median_ns=sorted(timing["warm"])[WARM // 2],
                snapshots=snapshots, cpu_ms=dict(cold=cold, warm=warm), leftover_processes=0)


async def trial(variant):
    import asyncio
    import subprocess
    import tempfile
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = command(home, variant)
        if variant != "reference":
            stage_candidate(home)
        read_job = worker_job()
        launched = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=2048)
        try:
            async with asyncio.timeout(180):
                report = await exercise(process, launched, sample, read_job)
            return dict(variant=variant, scope=SCOPES[variant], runtime_checked=variant != "status", **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


def main():
    import argparse
    import asyncio

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    group = parser.add_mutually_exclusive_group(required=True)
    for variant in SCOPES:
        group.add_argument("--" + variant, action="store_const", dest="variant", const=variant)
    parser.add_argument("--out", type=Path, help="New JSON report path")
    args = parser.parse_args()
    require(sys.platform == "win32", "Windows only")
    if args.out:
        require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
                "Choose a new JSON path")
    report = json.dumps(asyncio.run(trial(args.variant)), indent=2)
    if args.out:
        with args.out.open("x", encoding="utf-8") as output:
            output.write(report + "\n")
    print(report)


if __name__ == "__main__":
    try:
        if len(sys.argv) == 3 and sys.argv[1] == "--worker":
            worker(sys.argv[2])
        else:
            main()
    except Exception as error:
        import traceback
        markers = [str(frame.lineno) for frame in traceback.extract_tb(error.__traceback__) if frame.filename == __file__]
        raise SystemExit("Runtime benchmark failed (" + type(error).__name__ + ", lines " + "/".join(markers) + ")") from None
