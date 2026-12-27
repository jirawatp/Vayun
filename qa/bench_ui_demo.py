"""One cold and two warm Act tasks using the fixed, keyless UI demo.

Run --reference EXE and --rust EXE separately with the same guarded Windows
release library test executable. Space the launches externally. Both hosts
signal READY before Agent receives the first task. --python retains the
standalone staged bridge baseline without a test host. Cold includes host
creation. No cache flush or Tauri/WebView launch. Done includes four UI delays.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace

ROOT = next(p for p in Path(__file__).resolve().parents if (p / "qa/bench_native_agent.py").is_file())
sys.path.insert(0, str(ROOT / "qa"))
from bench_native_agent import Bridge, TITLES, elapsed
from bench_mcp_handoff import sample

BUILD = ROOT / "build"
STAGED = ROOT / "src-tauri/target/release/bridge"
TEST = "agent::demo_bench::direct_ui_demo"
PREFIX = b"VAYUN_DEMO_EVENT "
APPROVALS = (("Opening the File menu?", "Opening"), ("Clicking Export?", "Clicking"))


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def command(home, variant, host):
    # No inherited credentials, user profile, external commands or real driver path.
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "LOCALAPPDATA",
                              "APPDATA", "VAYUN_HOME"), str(home)))
    env.update(OTEL_SDK_DISABLED="true", NoDefaultCurrentDirectoryInExePath="1",
               VAYUN_BRIDGE_DIR=str(home / "absent"))
    if variant in ("python", "reference"):
        exe = STAGED / "runtime/python.exe"
        require(exe.is_file() and (STAGED / "openskydive_bridge/__main__.py").is_file()
                and not (STAGED / ".venv").exists(), "Packaged Python bridge not found")
    if variant == "python":
        env.update(PATH=str(home), VAYUN_PROVIDER="demo", VAYUN_PAUSE_ON_INPUT="1", VAYUN_BAR="1")
        return STAGED, env, [str(exe), "-B", "-s", "-E", "-m", "openskydive_bridge",
                             "--fake", "--step-delay", "1", "--confirm-all"]
    exe = host.resolve(strict=True)
    require(exe.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", exe.name.lower()),
            "Expected the compiled vayun_lib Windows test executable")
    env["VAYUN_BENCH_UI_DEMO"] = variant
    return home, env, [str(exe), "--ignored", "--exact", TEST, "--nocapture",
                       "--test-threads=1", "--format=terse"]


class Events:
    """Remove only libtest framing. Never print or persist untrusted output."""

    def __init__(self, stream, variant):
        self.stream = stream
        self.hosted = variant != "python"
        self.marker = b"1" if variant == "reference" else b"0"

    async def ready(self):
        while line := await self.stream.readline():
            if line.strip() == b"VAYUN_DEMO_READY " + self.marker:
                return
            require(line.strip() in (b"", b"running 1 test"), "Unexpected test host startup")
        raise RuntimeError("Test host closed before READY")

    async def readline(self):
        if not self.hosted:
            return await self.stream.readline()
        while line := await self.stream.readline():
            if line.startswith(PREFIX):
                return line[len(PREFIX):]
            require(not line.strip(), "Unexpected test output before a demo event")
        return b""

    async def finish(self):
        if not self.hosted:
            require(not await self.stream.readline(), "Unexpected trailing demo event")
            return
        closed = passed = False
        while line := await self.stream.readline():
            text = line.strip()
            if text == b"VAYUN_DEMO_CLOSED " + self.marker:
                require(not closed, "Multiple teardown markers")
                closed = True
            elif text.startswith(b"test result: ok. 1 passed; 0 failed;"):
                require(closed and not passed, "Missing teardown marker or multiple results")
                passed = True
            else:
                require(text in (b"", b"."), "Unexpected trailing test output")
        require(passed, "The isolated demo test did not pass")


class Demo(Bridge):
    """Bridge.agent checks the ordered event types, task IDs, step titles,
    numbers, dry flags, distinct approvals, exact summary and done count."""

    async def expect(self, kind, **fields):
        if kind == "confirm":
            index = self.counts["event"]["confirm"] % len(APPROVALS)
            fields["question"], fields["allow"] = APPROVALS[index]
        event = await super().expect(kind, **fields)
        if kind == "step":
            self.step_start = perf_counter_ns()
            if event["n"] == 1:
                self.first_step = elapsed(self.start)
        elif kind == "thinking" and self.step_start is not None:
            self.hold.append(elapsed(self.step_start))
            self.step_start = None
        return event

    async def run(self, index, start):
        self.start, self.step_start, self.hold = start, None, []
        first, done = await self.agent(f"a{index}", start)
        require(len(self.hold) == 4 and done - self.first_step >= 3900,
                "Missing one-second demonstration delays")
        return dict(first_response=first, first_step=self.first_step, done=done,
                    observed_step_ms=self.hold)


async def exercise(process, launch, variant):
    stream = Events(process.stdout, variant)
    demo = Demo(SimpleNamespace(stdin=process.stdin, stdout=stream))
    roots = {process.pid: None}
    timings, snapshots, cpu_ms = [], {}, {}
    host_timing = {}
    previous = 0
    if stream.hosted:
        await stream.ready()
        host_timing["ready_ms"] = elapsed(launch)
    for index, stage in enumerate(("cold", "warm_1", "warm_2")):
        start = perf_counter_ns() if index or stream.hosted else launch
        timing = await demo.run(index, start)
        if not index and stream.hosted:
            # Derive both perspectives from this single cold task. Keep
            # cold_ms measured from launch as in the standalone baseline.
            offset = (start - launch) / 1_000_000
            host_timing["first_request_at_ms"] = offset
            host_timing["first_request_ms"] = dict(timing)
            for key in ("first_response", "first_step", "done"):
                timing[key] += offset
        timings.append(timing)
        # Enumerate the process family outside each timed exchange.
        totals, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + int(variant == "reference") + totals["console"]
                and totals["python"] == int(variant != "rust")
                and not any(totals[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected demo process tree")
        require(not index or ids == roots, "The worker process tree changed during warm measurements")
        roots.update(ids)
        snapshots[stage] = totals
        cpu_ms[stage] = totals["cpu_ms"] - previous
        previous = totals["cpu_ms"]

    require(demo.counts["command"] == {"start": 3, "answer": 6}
            and demo.counts["event"] == {"thinking": 15, "confirm": 6, "step": 12, "done": 3}
            and not demo.counts["reply"], "Unexpected totals in demo trace")
    start = perf_counter_ns()
    process.stdin.close()
    await stream.finish()
    require(await process.wait() == 0, "Demo process failed")
    close = elapsed(start)
    leftover, _ = sample(roots)
    require(not leftover["processes"], "Demo process left a child running")
    warm = timings[1:]
    return dict(**host_timing, cold_ms=timings[0], warm_ms=warm,
                warm_median_ms={k: median(row[k] for row in warm) for k in ("first_response", "first_step", "done")},
                close_ms=close, snapshots=snapshots, cpu_ms=cpu_ms,
                counts=demo.counts, leftover_processes=0, launch_exit_code=process.returncode,
                teardown={"python": "bridge stdin EOF", "reference": "Agent restart, job close and child wait",
                          "rust": "Agent restart, native mailbox close"}[variant],
                verified_per_task=dict(mode="act", steps=TITLES, questions_and_buttons=APPROVALS,
                                       approval_steps=[2, 3], summary="Finished all 4 steps",
                                       step_delay_ms=984 if variant == "rust" else 1000))


async def trial(home, variant, host):
    cwd, env, argv = command(home, variant, host)
    launch = perf_counter_ns()
    process = await asyncio.create_subprocess_exec(
        *argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    created = elapsed(launch)
    try:
        async with asyncio.timeout(60):
            report = await exercise(process, launch, variant)
        return dict(process_create_ms=created, **report)
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--python", action="store_true")
    choice.add_argument("--reference", type=Path, metavar="EXE")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--out", type=Path, help="New JSON report path")
    args = parser.parse_args()
    require(sys.platform == "win32", "Windows counters are required")
    variant = "python" if args.python else "reference" if args.reference else "rust"
    BUILD.mkdir(exist_ok=True)
    default = "ui-demo-python.json" if args.python else f"ui-demo-host-{variant}.json"
    path = args.out or BUILD / default
    require(path.parent.is_dir() and path.suffix.lower() == ".json" and not path.exists(),
            "Choose a new JSON report path")
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        result = asyncio.run(trial(Path(tmp), variant, args.reference or args.rust))
    with path.open("x", encoding="utf8") as output:
        json.dump(dict(variant=variant, **result), output, indent=2)
        output.write("\n")
    print(path.name, "cold first response ms", round(result["cold_ms"]["first_response"], 3),
          "warm first response ms", round(result["warm_median_ms"]["first_response"], 3))
    if "first_request_ms" in result:
        print("ready ms", round(result["ready_ms"], 3),
              "request to first response ms", round(result["first_request_ms"]["first_response"], 3))


if __name__ == "__main__":
    main()
