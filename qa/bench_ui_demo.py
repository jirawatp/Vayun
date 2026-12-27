"""One cold and two warm Act tasks using the fixed, keyless UI demo.

Run --reference EXE and --rust EXE separately with the same guarded Windows
release library test executable. Space the launches externally. Both hosts
signal READY before Agent receives the first task. --python retains the
standalone staged bridge baseline without a test host. Cold includes host
creation. No cache flush or Tauri/WebView launch. Add --drive for the separate
Demo Drive trace with two simulated reads, a refused click and pause/resume.
With --drive --selective both workers ask about Delete, receive a refusal,
then simulate one ordinary named click without a question after the last read.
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


def command(home, variant, host, drive=False, portable=False, dictation=False, selective=False, saved=False):
    require(not saved or (variant in ("reference", "rust") and not (drive or portable or dictation)),
            "Saved Demo options require a hosted Handoff simulation")
    require(not selective or (drive and not portable and variant in ("reference", "rust")),
            "--selective requires --drive and a hosted worker")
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
    if dictation:
        env["VAYUN_BENCH_DICTATION"] = "1"
    if selective:
        env["VAYUN_BENCH_SELECTIVE"] = "1"
    if saved:
        env["VAYUN_BENCH_SAVED_DEMO"] = "1"
    if portable:
        env["VAYUN_BENCH_PORTABLE"] = "1"
    test = "agent::demo_bench::simulated_drive" if drive else TEST
    return home, env, [str(exe), "--ignored", "--exact", test, "--nocapture",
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


class DemoDrive(Bridge):
    """Always decline the question. Only the simulator handles the optional ordinary click."""

    def __init__(self, process, variant, selective=False):
        super().__init__(process)
        self.native = variant == "rust"
        self.selective = selective

    async def read_demo(self, task, n):
        return await self.simulated(task, n, f"{task}-{1 if n == 1 else 6}", "Looking at Demo",
                                    'computer.app("Demo").read()')

    async def simulated(self, task, n, step_id, title, code):
        start = perf_counter_ns()
        await self.send("step", task, id=step_id, title=title, code=code)
        await self.expect("step", task=task, title=title, n=n, dry=False)
        shown = perf_counter_ns()
        await self.expect("thinking", task=task)
        await self.expect("step_result", id=step_id, outcome="ran", note="", is_error=False,
                          content=[dict(type="text", text=f"Demo: nothing was clicked. Would have run:\n{code}")])
        duration = elapsed(start)
        require(duration >= 950, "Missing simulated step delay")
        return shown, duration

    async def run(self, index, start):
        task = f"a{index}"
        await self.send("drive", task, text="Check Demo", mode="act")
        await self.expect("thinking", task=task)
        first = elapsed(start)
        shown, before = await self.read_demo(task, 1)
        skip = f"{task}-skip"
        title = "Delete" if self.selective else "Check"
        warning = "Potentially sensitive action. " if self.selective else ""
        question = f"{warning}Allow this simulated action? {title}" if self.native else f"{title}?"
        begun = perf_counter_ns()
        await self.send("step", task, id=skip, title=title, code='computer.app("Demo").element(2).click()')
        prompt = await self.expect("confirm", task=task, step_id=skip, question=question,
                                   allow="Allow" if self.native else title)
        require(isinstance(prompt.get("id"), str) and 0 < len(prompt["id"]) <= 128, "Invalid question")
        await self.send("answer", task, id=prompt["id"], allow=False)
        if self.native:
            await self.expect("thinking", task=task)
        note = ("Approval was skipped or expired." if self.native
                else "Not run: the user chose Skip. Do something else, or finish.")
        await self.expect("step_result", id=skip, outcome="not_run", note=note, is_error=False, content=[])
        refusal = elapsed(begun)
        begun = perf_counter_ns()
        await self.send("pause", task)
        await self.expect("paused", task=task, resumable=True)
        await self.send("resume", task)
        await self.expect("resumed", task=task)
        if self.native:
            await self.expect("thinking", task=task)
        controls = elapsed(begun)
        _, after = await self.read_demo(task, 2)
        extra = {}
        if self.selective:
            _, extra["ordinary_click_ms"] = await self.simulated(
                task, 3, f"{task}-ordinary", "Check", 'computer.app("Demo").element(1).click()')
        begun = perf_counter_ns()
        await self.send("finish", task, summary="Checked Demo")
        await self.expect("done", task=task, summary="Checked Demo", steps=3 if self.selective else 2)
        return dict(first_response=first, first_step=(shown - start) / 1_000_000, done=elapsed(start),
                    read_ms=[before, after], refusal_ms=refusal, pause_resume_ms=controls,
                    finish_ms=elapsed(begun), **extra)

    def verify(self):
        extra = 3 if self.selective else 0
        require(self.counts["command"] == dict(drive=3, step=9 + extra, answer=3, pause=3, resume=3, finish=3)
                and self.counts["event"] == dict(thinking=(15 if self.native else 9) + extra,
                                                 step=6 + extra, confirm=3, paused=3, resumed=3, done=3)
                and self.counts["reply"] == dict(step_result=9 + extra), "Unexpected totals in Demo Drive")
        details = dict(declined_title="Delete", simulated_clicks_without_prompt=1,
                       confirm_all=False, confirm_risky=True) if self.selective else {}
        return dict(mode="act", reads=2, declined_clicks=1, pauses=1, resumes=1,
                    summary="Checked Demo", step_delay_ms=1000, **details)


async def exercise(process, launch, variant, drive=False, selective=False):
    stream = Events(process.stdout, variant)
    io = SimpleNamespace(stdin=process.stdin, stdout=stream)
    demo = DemoDrive(io, variant, selective) if drive else Demo(io)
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

    if drive:
        verified = demo.verify()
    else:
        require(demo.counts["command"] == {"start": 3, "answer": 6}
                and demo.counts["event"] == {"thinking": 15, "confirm": 6, "step": 12, "done": 3}
                and not demo.counts["reply"], "Unexpected totals in demo trace")
        verified = dict(mode="act", steps=TITLES, questions_and_buttons=APPROVALS,
                        approval_steps=[2, 3], summary="Finished all 4 steps",
                        step_delay_ms=984 if variant == "rust" else 1000)
    start = perf_counter_ns()
    process.stdin.close()
    await stream.finish()
    require(await process.wait() == 0, "Demo process failed")
    close = elapsed(start)
    leftover, _ = sample(roots)
    require(not leftover["processes"], "Demo process left a child running")
    warm = timings[1:]
    if drive:
        # Process counters are cumulative. Never sum snapshots or include
        # the Python orchestration process in the measured family.
        host_timing["totals"] = dict(snapshots["warm_2"],
                                     work_ms=host_timing["first_request_ms"]["done"]
                                     + sum(row["done"] for row in warm))
    return dict(**host_timing, cold_ms=timings[0], warm_ms=warm,
                warm_median_ms={k: median(row[k] for row in warm) for k in ("first_response", "first_step", "done")},
                close_ms=close, snapshots=snapshots, cpu_ms=cpu_ms,
                counts=demo.counts, leftover_processes=0, launch_exit_code=process.returncode,
                teardown={"python": "bridge stdin EOF", "reference": "Agent restart, job close and child wait",
                          "rust": "Agent restart, native mailbox close"}[variant],
                trace="demo_drive_selective" if selective else "demo_drive" if drive else "ui_demo",
                verified_per_task=verified)


async def trial(home, variant, host, drive=False, portable=False, dictation=False, selective=False, saved=False):
    cwd, env, argv = command(home, variant, host, drive, portable, dictation, selective, saved)
    launch = perf_counter_ns()
    process = await asyncio.create_subprocess_exec(
        *argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    created = elapsed(launch)
    try:
        async with asyncio.timeout(60):
            report = await exercise(process, launch, variant, drive, selective)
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
    parser.add_argument("--dictation", action="store_true", help="Explicit WebView dictation settings, no device")
    parser.add_argument("--portable", action="store_true", help="Measure the dedicated Rust portable worker")
    parser.add_argument("--drive", action="store_true", help="Use the simulated MCP Drive worker trace")
    parser.add_argument("--selective", action="store_true", help="Use risk-based approval with --drive")
    parser.add_argument("--saved-demo", action="store_true",
                        help="Timed remote Demo with saved background input and early speech, both inactive")
    parser.add_argument("--out", type=Path, help="New JSON report path")
    args = parser.parse_args()
    require(sys.platform == "win32", "Windows counters are required")
    variant = "python" if args.python else "reference" if args.reference else "rust"
    BUILD.mkdir(exist_ok=True)
    default = "ui-demo-python.json" if args.python else f"ui-demo-host-{variant}.json"
    if args.portable:
        require(args.rust and not args.drive, "--portable requires --rust and a bar task")
        default = "portable-demo-host-rust.json"
    if args.drive:
        require(not args.python, "--drive requires --reference or --rust")
        default = f"demo-drive-host-{variant}.json"
    if args.selective:
        require(args.drive, "--selective requires --drive")
        default = "selective-" + default
    if args.dictation:
        require(not args.python and not args.portable, "Dictation needs the full app selector")
        default = "dictation-" + default
    if args.saved_demo:
        default = f"demo-handoff-saved-{variant}.json"
    path = args.out or BUILD / default
    require(path.parent.is_dir() and path.suffix.lower() == ".json" and not path.exists(),
            "Choose a new JSON report path")
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        result = asyncio.run(trial(Path(tmp), variant, args.reference or args.rust,
                                   args.drive, args.portable, args.dictation, args.selective, args.saved_demo))
        if args.saved_demo:
            result.update(trace="timed_demo_handoff", background_input=True, early_start=True)
        if args.dictation:
            result["dictation"] = True
        if args.portable:
            result["portable"] = True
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
