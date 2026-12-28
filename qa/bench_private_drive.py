"""One Windows Private Drive worker. Compare only the out-of-scope refusal path.

The reference uses the checkout's Python command parser, Session, Driver, gate
and Windows stdin polling. Rust uses a library test with the native engine.
Both receive one cold and 30 warm reads of an unshared app. No approval,
desktop, model or MCP client. Timings include each host's pipe handling.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from time import perf_counter_ns
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_local_visual import JobMismatch, check_job, elapsed, offline, require, worker_job

BUILD = ROOT / "build"
TEST = "native_agent::tests::private_drive_benchmark"
MARKER = "VAYUN_BENCH_PRIVATE_DRIVE"
READY = b"VAYUN_PRIVATE_READY"
EVENT = b"VAYUN_PRIVATE_EVENT "
CLOSED = b"VAYUN_PRIVATE_CLOSED"
PROFILE = ("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "VAYUN_HOME")
ARGS = ("--private-app", "Notes", "--confirm-all")
WARM = 30
REFERENCE_NOTE = (
    'Not run: Private mode shares only "Notes", and this code could reach past it. Use computer.app("Notes") and '
    "nothing else on the screen, with no imports, classes, class patterns, str.format or hidden names."
)
RUST_NOTE = "Private mode requires the selected app. No action was sent."


class Scenario(NamedTuple):
    """The entry point supplies a fixed refusal trace, never an operator-provided command."""
    script: str
    trace: str
    test: str
    marker: str
    ready: bytes
    event: bytes
    closed: bytes
    args: tuple[str, ...]
    reference_note: str
    rust_note: str
    title: str
    code: str
    background: bool = False


PRIVATE = Scenario(__file__, "private_drive_other_app", TEST, MARKER, READY, EVENT, CLOSED, ARGS,
                   REFERENCE_NOTE, RUST_NOTE, "Read Mail", 'computer.app("Mail").read()')


def commands(case=PRIVATE):
    base = dict(dir="command", task="d1")
    yield dict(base, type="drive", mode="act", text="Check Notes")
    for i in range(1 + WARM):
        yield dict(base, type="step", id=f"s{i}", title=case.title, code=case.code)
    yield dict(base, type="finish", summary="Finished checks")


def encode(command):
    return json.dumps(command, separators=(",", ":")) + "\n"


async def reference(case=PRIVATE):
    """Use the production Drive path with no implementation of desktop or agent I/O."""
    from contextlib import nullcontext

    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode
            and os.environ.get("VAYUN_BACKGROUND_INPUT") == ("1" if case.background else None)
            and os.environ.get(case.marker) == "1" and not {"PATH", "VAYUN_TASK_POLICY"} & os.environ.keys()
            and all(os.environ.get(k) == str(Path.cwd()) for k in PROFILE), "Use the isolated runner")
    # The asyncio proactor owns its wakeup socket before the worker starts.
    sys.addaudithook(offline)
    sys.path[:0] = [str(ROOT / "bridge"), str(Path(sys.executable).parent / "Lib/site-packages")]
    from openskydive_bridge import __main__ as bridge

    class NoDevice:
        def turn(self):
            return nullcontext()

        async def call(self, *_):
            raise RuntimeError("No desktop or model in this benchmark")

        run = call

    args = bridge._arguments(sys.argv[2:])
    output = bridge.claim_stdout()
    reader = bridge.stdin_reader()
    scrub = bridge.Redactor.from_env({}).scrub
    expected = iter(commands(case))

    async def checked_read():
        line = await reader()
        command = next(expected, None)
        require(line == (encode(command) if command else ""), "Unexpected benchmark command")
        return line

    def emit(line):
        print(case.event.decode() + line, file=output, flush=True)

    device = NoDevice()
    driving = bridge.Driving(device, lambda reply: emit(bridge.encode_reply(reply, scrub)))
    session = bridge.Session(device, lambda event: emit(bridge.encode_event(event, scrub)),
                             scope=bridge._scope(args), confirm_all=args.confirm_all, driving=driving)
    print(case.ready.decode(), file=output, flush=True)
    await bridge.serve(checked_read, session)
    print(case.closed.decode(), file=output, flush=True)


def command(home, rust, case=PRIVATE):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(PROFILE, str(home)))
    env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BRIDGE_DIR=str(home / "absent"))
    env[case.marker] = "1"
    if rust is None:
        if case.background:
            env["VAYUN_BACKGROUND_INPUT"] = "1"
        exe = ROOT / "src-tauri/target/release/bridge/runtime/python.exe"
        require(exe.is_file(), "Expected the staged Windows interpreter")
        return env, [str(exe), "-I", "-B", "-S", str(Path(case.script).resolve()), "--worker", *case.args]
    exe = rust.resolve(strict=True)
    require(exe.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", exe.name.lower()),
            "Expected the reviewed Windows library test executable")
    return env, [str(exe), "--ignored", "--exact", case.test, "--nocapture", "--test-threads=1", "--format=terse"]


async def line(stream):
    for _ in range(4):
        value = await stream.readline()
        require(value.endswith(b"\n") and len(value) <= 2048, "Missing or oversized line")
        if value.strip():
            return value.rstrip(b"\r\n")
    raise ValueError("Excessive framing")


def verify(raw, expected, case=PRIVATE):
    def unique(pairs):
        require(len(dict(pairs)) == len(pairs), "Duplicate event field")
        return dict(pairs)

    require(raw.startswith(case.event), "Missing event")
    message = json.loads(raw[len(case.event):], object_pairs_hook=unique)
    require(message == expected and all(type(message[k]) is type(v) for k, v in expected.items()),
            "Unexpected Drive result")


class LaunchAudit:
    """Keep failed diagnostics only for extra starts that ended before the cold sample.

    An unexpected active process, forced termination, process replacement,
    late launch or incomplete cleanup still aborts the trace. Never promote
    these diagnostics to a passing report.
    """

    def __init__(self, read):
        self.read = read
        self.extra = None
        self.observed = {}

    async def check(self, phase, console):
        finished = phase == "closed"
        try:
            await check_job(self.read, console, finished=finished)
        except JobMismatch as error:
            total, active, terminated, consoles, _ = error.args
            expected = 2 + console
            if consoles not in (0, 1) or terminated or total <= expected:
                raise
            if phase == "cold":
                self.extra = (total, console)
            if self.extra != (total, console):
                raise
            if finished and active == 2 and console == 1:
                # Like check_job, allow 500 ms for the observed console to exit.
                for _ in range(25):
                    await asyncio.sleep(.02)
                    current, active, killed = self.read()
                    if current != total or killed:
                        raise
                    if active == 1:
                        break
            if active != (1 if finished else expected):
                raise
            self.observed[phase] = dict(total=total, active=active, expected=expected, terminated=terminated)
        else:
            require(self.extra is None, "Job counters changed")

    def report(self):
        if not self.extra:
            return {}
        require(set(self.observed) == {"cold", "warm", "closed"}, "Incomplete process audit")
        return dict(process_check="failed", unexpected_launches=self.observed)


def reject_failed_report(data):
    if "unexpected_launches" in data:
        sys.exit("Failed process count. Saved diagnostic only: " + str(data["unexpected_launches"]))


async def exercise(process, launch, rust, sample, read_job, case=PRIVATE):
    from statistics import median

    audit = LaunchAudit(read_job)
    stream = process.stdout
    first = await line(stream)
    if rust and first == b"running 1 test":
        first = await line(stream)
    require(first == case.ready, "Missing worker greeting")
    ready = elapsed(launch)
    snapshots, roots = {}, {process.pid: None}
    sequence = iter(commands(case))

    async def exchange(expected):
        request = encode(next(sequence)).encode()
        start = perf_counter_ns()
        process.stdin.write(request)
        await process.stdin.drain()
        raw = await line(stream)
        duration = elapsed(start)
        verify(raw, expected, case)
        return duration

    async def snapshot(phase):
        totals, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + totals["console"] and totals["python"] == int(not rust)
                and not any(totals[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected worker tree")
        require(phase == "cold" or roots == ids, "Worker changed")
        await audit.check(phase, totals["console"])
        roots.update(ids)
        snapshots[phase] = totals

    async def denied(i):
        return await exchange(dict(dir="reply", type="step_result", id=f"s{i}", outcome="not_run",
                                   content=[], note=case.rust_note if rust else case.reference_note, is_error=False))

    drive = await exchange(dict(dir="event", type="thinking", task="d1"))
    cold = await denied(0)
    first_denial = elapsed(launch)
    await snapshot("cold")
    start = perf_counter_ns()
    warm = [await denied(i) for i in range(1, WARM + 1)]
    batch = elapsed(start)
    await snapshot("warm")
    finish = await exchange(dict(dir="event", type="done", task="d1", steps=0, summary="Finished checks"))
    start = perf_counter_ns()
    process.stdin.close()
    require(await line(stream) == case.closed, "Missing worker shutdown")
    acknowledged = perf_counter_ns()
    if rust:
        result = await line(stream)
        if result == b".":
            result = await line(stream)
        require(result.startswith(b"test result: ok. 1 passed; 0 failed;"), "Missing Rust test")
    for _ in range(4):
        tail = await stream.readline()
        if not tail:
            break
        require(not tail.strip(), "Unexpected trailing output")
    else:
        raise ValueError("Excessive output")
    drained = perf_counter_ns()
    require(await process.wait() == 0, "Unexpected worker exit")
    exited = perf_counter_ns()
    await audit.check("closed", snapshots["warm"]["console"])
    audited = perf_counter_ns()
    # Preserve the full wall-clock interval. These sequential spans include
    # any scheduling delay before the consumer can observe each boundary.
    close_ms = (audited - start) / 1_000_000
    close_ns = dict(acknowledgement=acknowledged - start, stdout_eof=drained - acknowledged,
                    process_wait=exited - drained, job_audit=audited - exited)
    require(not sample(roots)[0]["processes"], "Worker or child survived shutdown")
    cpu = snapshots["cold"]["cpu_ms"]
    warm_cpu = snapshots["warm"]["cpu_ms"] - cpu
    require(cpu >= 0 and warm_cpu >= 0, "Invalid CPU counters")
    return dict(trace=case.trace, denied=1 + WARM, executed=0,
                ready_ms=ready, launch_through_first_denial_ms=first_denial, drive_ms=drive,
                cold_denial_ms=cold, warm_denial_ms=dict(samples=warm, median=median(warm), p95=sorted(warm)[28]),
                warm_batch_ms=batch, finish_ms=finish, close_ms=close_ms, close_ns=close_ns,
                snapshots=snapshots,
                cpu_ms=dict(cold=cpu, warm=warm_cpu), leftover_processes=0, **audit.report())


async def trial(rust, sample, case=PRIVATE, *, pipe_only=False):
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = command(home, rust, case)
        flags = subprocess.DETACHED_PROCESS if pipe_only else subprocess.CREATE_NO_WINDOW
        read_job = worker_job()
        try:
            launch = perf_counter_ns()
            process = await asyncio.create_subprocess_exec(
                *argv, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                creationflags=flags, limit=4096)
            created = elapsed(launch)
            try:
                spawned = read_job()
                async with asyncio.timeout(60):
                    report = await exercise(process, launch, rust is not None, sample, read_job, case)
                require(not any(home.iterdir()), "Unexpected worker files")
                return dict(process_create_ms=created, pipe_only=pipe_only, job_at_spawn=spawned,
                            notifications=read_job.notifications(process.pid), **report)
            finally:
                if process.returncode is None:
                    process.kill()
                    await process.wait()
        finally:
            read_job.close()


def main(case=PRIVATE, description=__doc__):
    parser = argparse.ArgumentParser(description=description, allow_abbrev=False)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--reference", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--out", type=Path, required=True, help="New JSON report")
    parser.add_argument("--pipe-only", action="store_true", help="Do not allocate a hidden console for this worker")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    from qa.bench_mcp_handoff import sample

    BUILD.mkdir(exist_ok=True)
    require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
            "Choose a new JSON path")
    variant = "reference" if args.reference else "rust"
    data = asyncio.run(trial(args.rust, sample, case, pipe_only=args.pipe_only))
    with args.out.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    reject_failed_report(data)
    print(variant, "first denial ms", data["launch_through_first_denial_ms"],
          "warm median ms", data["warm_denial_ms"]["median"])


def run(case, description):
    try:
        if sys.argv[1:] == ["--worker", *case.args]:
            asyncio.run(reference(case))
        else:
            main(case, description)
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        name = "Background" if case.background else "Private"
        sys.exit(f"Offline {name} Drive benchmark failed.")


if __name__ == "__main__":
    run(PRIVATE, __doc__)
