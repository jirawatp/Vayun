"""Offline Windows request-building microbenchmark. Run one variant at a time.

--reference uses Vayun's Python ChatWire (local chat brain) plus the installed
HTTPX JSON encoder. --rust uses the local planner's ignored library test. The
two envelopes differ. Both start with the latest synthetic read already encoded.
This measures neither the full Jiuwen agent nor capture, inference or input.
Each launch includes the respective test host, with no cache flush.
With --rust, --plan single or --plan batch instead measures four
simulated inputs including the planner and local checks. No model runs.
"""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
FIXTURE = ROOT / "assets/appearance/setup-custom.png"
DIGEST = "7af07c98e74f43cbfa6da1f96250cd88fdb026c540d2f9c1ee06ab4b63242d03"
PNG = 129200
ENCODED = ((PNG + 2) // 3) * 4
WARM = 51
TEST = "native_agent::planner::tests::visual_wire_benchmark"
PLAN_TEST = "native_agent::planner::tests::local_visual::plan_comparison::bar_plan_benchmark"
READY = b"VAYUN_VISUAL_READY"
RESULT = b"VAYUN_VISUAL_RESULT "
GOAL = "Read the active window."
CAPTION = "Image: window 1040x1180 px"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def preflight_report(path, *, separate_failure=False):
    """Check every possible output before launching. Still create the file exclusively."""
    require(path.parent.is_dir() and path.suffix.lower() == ".json", "Choose a new JSON path")
    paths = (path, path.with_suffix(".failed.json")) if separate_failure else (path,)
    require(not any(os.path.lexists(p) for p in paths), "Choose a new JSON path")


def fixture():
    require(not FIXTURE.is_symlink() and FIXTURE.stat().st_size == PNG, "Wrong fixture")
    data = FIXTURE.read_bytes()
    require(hashlib.sha256(data).hexdigest() == DIGEST, "Unexpected fixture contents")
    return data


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("Unexpected I/O in request builder")


def reference():
    # This path runs only in the isolated staged Python worker. No .pth, site
    # customization, profile, key lookup, HTTP client or model endpoint.
    require(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode, "Use the harness")
    sys.addaudithook(offline)
    site = Path(sys.executable).parent / "Lib/site-packages"
    sys.path[:0] = [str(ROOT / "bridge"), str(site)]
    from openskydive_bridge import chat_wire
    from httpx._content import encode_json

    class EncodeOnly:
        """Intercept ChatWire._ask at AsyncClient.stream, before transport."""
        is_success = True

        def __init__(self, *, trust_env, follow_redirects, timeout):
            require(not trust_env and not follow_redirects and timeout is None, "Unexpected client options")

        async def __aenter__(self):
            return self

        async def __aexit__(self, *_):
            pass

        def stream(self, method, url, *, json, headers):
            require(method == "POST" and not headers, "Unexpected request metadata")
            _, body = encode_json(json)
            self.payload = next(iter(body))
            return self

    class OfflineWire(chat_wire.ChatWire):
        async def _turn(self, response):
            return response.payload  # End at serialization, with no response parsing.

    chat_wire.httpx.AsyncClient = EncodeOnly
    wire = OfflineWire({"VAYUN_API_BASE": "http://127.0.0.1:1/v1", "VAYUN_MODEL": "local-test"})
    image = base64.b64encode(fixture()).decode("ascii")

    async def prepare():
        await wire.open("Propose one next step based only on the latest approved read.", ())
        await wire.text(GOAL)
        await wire.text("Notes\n" + CAPTION)
        await wire.picture(image)
        return await wire._ask()

    def build():
        # All stages are synchronous under EncodeOnly. No event loop or sockets.
        work = prepare()
        try:
            work.send(None)
        except StopIteration as done:
            return done.value
        finally:
            work.close()
        raise RuntimeError("Unexpected asynchronous work")

    print(READY.decode(), flush=True)
    for phase, count in (("cold", 1), ("warm", WARM)):
        require(sys.stdin.readline(16) == phase + "\n", "Unexpected phase")
        times = []
        for _ in range(count):
            start = perf_counter_ns()
            payload = build()
            times.append(perf_counter_ns() - start)
            size = len(payload)
            # Check outside the timer. Never write image data or request text.
            require(payload.count(b"data:image/") == 1 and image.encode("ascii") in payload,
                    "Expected exactly one approved frame")
            del payload
        print(RESULT.decode() + json.dumps(dict(ns=times, bytes=size, png=PNG)), flush=True)
    require(sys.stdin.readline(16) == "quit\n", "Missing teardown")


def command(home, rust):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "VAYUN_HOME"), str(home)))
    env.update(NoDefaultCurrentDirectoryInExePath="1", VAYUN_BRIDGE_DIR=str(home / "absent"))
    if rust is None:
        runtime = ROOT / "src-tauri/target/release/bridge/runtime"
        exe = runtime / "python.exe"
        require(exe.is_file() and (runtime / "Lib/site-packages/httpx/_content.py").is_file(),
                "Expected the staged Windows interpreter with HTTPX")
        argv = [str(exe), "-I", "-B", "-S", str(Path(__file__).resolve()), "--worker"]
    else:
        exe = rust.resolve(strict=True)
        require(exe.is_file() and re.fullmatch(r"vayun_lib-[0-9a-f]+\.exe", exe.name.lower()),
                "Expected the reviewed Windows library test executable")
        argv = [str(exe), "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1", "--format=terse"]
    return env, argv


def fields(pairs):
    require(len(dict(pairs)) == len(pairs), "Duplicate field")
    return dict(pairs)


def result(line, count):
    require(line.startswith(RESULT) and len(line) <= 2048, "Missing or oversized result")
    data = json.loads(line[len(RESULT):], object_pairs_hook=fields)
    require(type(data) is dict and data.keys() == {"ns", "bytes", "png"}, "Unexpected report fields")
    require(type(data["png"]) is int and data["png"] == PNG and type(data["bytes"]) is int
            and ENCODED < data["bytes"] < ENCODED + 16384, "Unexpected request size")
    ns = data["ns"]
    require(type(ns) is list and len(ns) == count and all(type(t) is int and 0 < t < 60_000_000_000 for t in ns),
            "Unexpected timing sample")
    return ns, data["bytes"]


def elapsed(start):
    return (perf_counter_ns() - start) / 1_000_000


class JobMismatch(Exception):
    """Only numeric job counters may leave a failed measurement."""


def notification_counts(events, harness, worker):
    """Return only counts. Packets can be missing, so job accounting stays authoritative."""
    result = dict(harness_started=0, worker_started=0, worker_exit=0, other_started=0,
                  other_exit=0, other_abnormal=0, other_paired=0, active_limit=0)
    seen = set()
    starts_before = exits_before = 0
    for message, pid in events:
        if message == 3:  # JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT
            result["active_limit"] += 1
        elif pid and message == 6:  # JOB_OBJECT_MSG_NEW_PROCESS
            if pid == harness:
                result["harness_started"] += 1
            elif pid == worker:
                result["worker_started"] += 1
            else:
                result["other_started"] += 1
                starts_before += int(not result["worker_started"])
                seen.add(pid)
        elif pid and message in (7, 8):  # EXIT_PROCESS or ABNORMAL_EXIT_PROCESS
            if pid == worker:
                result["worker_exit"] += 1
            elif pid != harness:
                result["other_exit"] += 1
                exits_before += int(not result["worker_started"])
                result["other_abnormal"] += int(message == 8)
                if pid in seen:
                    result["other_paired"] += 1
                    seen.remove(pid)
    # Packet order only, not timestamps or evidence of parentage. Missing
    # or duplicate worker-start packets leave the relative order unknown.
    if result["worker_started"] == 1:
        result.update(other_started_before_worker=starts_before, other_exit_before_worker=exits_before,
                      other_started_after_worker=result["other_started"] - starts_before,
                      other_exit_after_worker=result["other_exit"] - exits_before)
    return result


def watch_job(api, job, configure, bind):
    """A private completion port, polled once after timing. No sampling thread or extra process."""
    import ctypes as ct
    from ctypes import wintypes as win

    class Association(ct.Structure):
        _fields_ = [("key", ct.c_void_p), ("port", win.HANDLE)]

    create = bind(api, "CreateIoCompletionPort", win.HANDLE, win.HANDLE, win.HANDLE, ct.c_size_t, win.DWORD)
    close = bind(api, "CloseHandle", win.BOOL, win.HANDLE)
    get = api.GetQueuedCompletionStatus
    get.argtypes = win.HANDLE, ct.POINTER(win.DWORD), ct.POINTER(ct.c_size_t), ct.POINTER(ct.c_void_p), win.DWORD
    get.restype = win.BOOL
    port = create(win.HANDLE(-1), None, 0, 1)
    link = Association(1, port)
    try:
        configure(job, 7, ct.byref(link), ct.sizeof(link))  # JobObjectAssociateCompletionPortInformation
    except BaseException:
        close(port)
        raise

    def notifications(pid):
        message, key, value = win.DWORD(), ct.c_size_t(), ct.c_void_p()
        events = []
        for _ in range(64):
            if not get(port, ct.byref(message), ct.byref(key), ct.byref(value), 0):
                require(ct.get_last_error() == 258, "Job notification query failed")  # WAIT_TIMEOUT
                return notification_counts(events, os.getpid(), pid)
            require(key.value == 1, "Unexpected completion key")
            events.append((message.value, value.value))
        raise ValueError("Too many job notifications")

    return notifications, lambda: close(port)


def worker_job():
    """Keep the existing CPU and memory caps. Bound the host and optional console separately."""
    import ctypes as ct
    from ctypes import wintypes as win
    from scripts import test_windows as limits

    api = ct.WinDLL("kernel32", use_last_error=True)
    query = api.QueryInformationJobObject
    cpu, parent = limits.CpuRate(), limits.Limits()
    hard = limits.JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | limits.JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP
    if not (query(None, limits.CPU_RATE_CONTROL_INFORMATION, ct.byref(cpu), ct.sizeof(cpu), None)
            and query(None, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(parent), ct.sizeof(parent), None)
            and cpu.flags & hard == hard and 0 < cpu.rate <= 1000
            and parent.flags & limits.JOB_OBJECT_LIMIT_JOB_MEMORY and 0 < parent.job_memory <= 2 * 1024**3
            and parent.flags & limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE):
        limits.limit_process_tree()
    perf = limits.Performance()
    require(ct.WinDLL("psapi").GetPerformanceInfo(ct.byref(perf), ct.sizeof(perf)), "Memory check failed")
    mib = perf.page / 1024**2
    require(not limits.pressure(perf.available * mib, perf.commit * mib, perf.limit * mib), "Low memory headroom")

    ptr, handle = ct.c_void_p, win.HANDLE
    create = limits._bind(api, "CreateJobObjectW", handle, ptr, win.LPCWSTR)
    configure = limits._bind(api, "SetInformationJobObject", win.BOOL, handle, ct.c_int, ptr, win.DWORD)
    assign = limits._bind(api, "AssignProcessToJobObject", win.BOOL, handle, handle)
    current = limits._bind(api, "GetCurrentProcess", handle)
    query = limits._bind(api, "QueryInformationJobObject", win.BOOL, handle, ct.c_int, ptr, win.DWORD, ptr)
    job = create(None, None)
    rules = limits.Limits()
    rules.flags = limits.JOB_OBJECT_LIMIT_ACTIVE_PROCESS | limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    rules.active_process_limit = 3  # This runner, one backend, and at most its Windows console.
    configure(job, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(rules), ct.sizeof(rules))
    notifications, close = watch_job(api, job, configure, limits._bind)
    assign(job, current())

    def read():
        stats = limits.Accounting()
        query(job, 1, ct.byref(stats), ct.sizeof(stats), None)
        return stats.total, stats.active, stats.terminated

    require(read() == (1, 1, 0), "Expected only the harness")
    read.notifications = notifications
    read.close = close
    return read


async def check_job(read, console, *, finished=False):
    import asyncio
    # Only an observed conhost can explain a third process. Allow a short
    # tail after process.wait(), without ever starting another process.
    expected = 2 + console
    for attempt in range(26):
        total, active, terminated = read()
        if console not in (0, 1) or total != expected or terminated:
            break
        if active == (1 if finished else expected):
            return
        if not finished or active > expected or attempt == 25:
            break
        await asyncio.sleep(.02)
    raise JobMismatch(total, active, terminated, console, int(finished))


class WorkerAudit:
    """Keep a failed trace only for stable excess starts that already exited."""

    def __init__(self, read, *, pipe_only=False, diagnose=True):
        self.read = read
        self.pipe_only = pipe_only
        self.diagnose = diagnose
        self.extra = None
        self.observed = {}
        self.ready_total = None

    def ready(self, spawned):
        current = self.read()
        if self.pipe_only:
            # A detached host has exactly the runner and worker. Preserve
            # excess lifetime counts for diagnostics only if already stable.
            total, active, terminated = current
            # There can be one additional active process under the three
            # process limit at spawn. It must be gone before any work. A
            # falling active count with the same excess lifetime total is
            # a failed diagnostic, just like an exit just before spawn was
            # sampled. A new launch, termination or surviving extra aborts.
            exited_before_ready = self.diagnose and total > 2 and spawned == (total, 3, 0)
            if total < 2 or active != 2 or terminated:
                raise JobMismatch(*current, 0, 0)
            if spawned is not None and spawned != current and not exited_before_ready:
                raise JobMismatch(*current, 0, 0)
            self.ready_total = total
        return current

    async def check(self, phase, console):
        import asyncio
        finished = phase in ("closed", "exit")
        if self.pipe_only and console:
            raise JobMismatch(*self.read(), console, int(finished))
        try:
            await check_job(self.read, console, finished=finished)
        except JobMismatch as error:
            total, active, terminated, consoles, _ = error.args
            expected = 2 + console
            if not self.diagnose or consoles not in (0, 1) or terminated or total <= expected:
                raise
            if self.ready_total is not None and total != self.ready_total:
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
            require(self.extra is None and self.ready_total in (None, 2), "Job counters changed")


def plan_result(line, count, phase, mode):
    prefix = b"VAYUN_PLAN_RESULT "
    require(line.startswith(prefix) and len(line) <= 2048, "Invalid plan report")
    data = json.loads(line[len(prefix):], object_pairs_hook=fields)
    keys = {"model_calls", "image_requests", "request_bytes", "read_and_input_prompts"}
    require(data.keys() == keys | {"phase", "ns"} and data.pop("phase") == phase, "Wrong phase")
    ns = data.pop("ns")
    require(type(ns) is list and len(ns) == count
            and all(type(t) is int and 0 < t < 60_000_000_000 for t in ns), "Unexpected plan timing")
    expected = (3, 2, 11) if mode == "batch" else (6, 5, 9)
    require(all(type(v) is int for v in data.values())
            and (data["model_calls"], data["image_requests"], data["read_and_input_prompts"]) == expected
            and ENCODED * expected[1] < data["request_bytes"] < ENCODED * expected[1] + 16384 * expected[0],
            "Unexpected plan costs")
    return ns, data


async def exercise(process, launched, rust, sample, read_job, plan=None, *, pipe_only=False, spawned=None):
    # Accept only the expected libtest framing and numeric results. A filtered
    # test executable can exit successfully after running zero tests.
    for _ in range(5):
        line = (await process.stdout.readline()).strip()
        if line == (b"VAYUN_PLAN_READY" if plan else READY):
            break
        require(rust and line in (b"", b"running 1 test"), "Unexpected worker greeting")
    else:
        raise ValueError("Missing READY")
    ready_ms = elapsed(launched)
    audit = WorkerAudit(read_job, pipe_only=pipe_only, diagnose=bool(plan))
    job_at_ready = audit.ready(spawned)
    roots = {process.pid: None}
    snapshots, timing, costs = {}, {}, {}
    previous = 0
    size = None

    for phase, count in (("cold", 1), ("warm", 30 if plan else WARM)):
        start = perf_counter_ns()
        process.stdin.write((phase + "\n").encode())
        await process.stdin.drain()
        line = await process.stdout.readline()
        costs[phase] = elapsed(start)
        if phase == "cold":
            through_first = elapsed(launched)
        timing[phase], length = plan_result(line.strip(), count, phase, plan) if plan else result(line.strip(), count)
        require(size in (None, length), "Request size changed on repeat")
        size = length
        totals, ids = sample(roots, driver_counts=True)
        require(process.pid in ids and len(ids) == 1 + totals["console"] and totals["python"] == int(not rust)
                and not any(totals[k] for k in ("driver", "capture_helper", "session_helper", "native_adapter")),
                "Unexpected worker tree")
        require(phase == "cold" or roots == ids, "Worker process changed")
        await audit.check(phase, totals["console"])
        require(totals["cpu_ms"] >= previous, "Invalid worker CPU counter")
        snapshots[phase] = totals
        roots.update(ids)
        previous = totals["cpu_ms"]

    start = perf_counter_ns()
    process.stdin.write(b"quit\n")
    await process.stdin.drain()
    process.stdin.close()
    passed = False
    for _ in range(10):
        line = await process.stdout.readline()
        if not line:
            break
        require(rust, "Extra worker output")
        if line.startswith(b"test result: ok. 1 passed; 0 failed;"):
            require(not passed, "Multiple test summaries")
            passed = True
        else:
            require(line.strip() in (b"", b"."), "Unexpected test output")
    else:
        raise ValueError("Excessive output")
    require(rust == passed and await process.wait() == 0, "Worker failed")
    await audit.check("exit", snapshots["warm"]["console"])
    close_ms = elapsed(start)
    require(not sample(roots)[0]["processes"], "Worker or child survived shutdown")
    values = sorted(timing["warm"])
    if plan:
        return dict(trace="four_simulated_inputs", process_check="failed" if audit.observed else "passed",
                    unexpected_processes=audit.observed, png_bytes=PNG, **size,
                    ready_ms=ready_ms, job_at_ready=job_at_ready,
                    launch_through_first_ms=through_first, round_trip_ms=costs, close_ms=close_ms,
                    cold_ns=timing["cold"][0], warm_ns=timing["warm"], warm_median_ns=(values[14] + values[15]) / 2,
                    warm_p95_ns=values[28], snapshots=snapshots, cpu_ms=dict(cold=snapshots["cold"]["cpu_ms"],
                    warm=snapshots["warm"]["cpu_ms"] - snapshots["cold"]["cpu_ms"]), leftover_processes=0)
    return dict(trace="one_approved_png_to_json", png_bytes=PNG, serialized_bytes=size, ready_ms=ready_ms,
                job_at_ready=job_at_ready,
                launch_through_first_ms=through_first, round_trip_ms=costs, close_ms=close_ms,
                cold_ns=timing["cold"][0], warm_ns=timing["warm"], warm_median_ns=values[25], warm_p95_ns=values[48],
                snapshots=snapshots, cpu_ms=dict(cold=snapshots["cold"]["cpu_ms"],
                                               warm=snapshots["warm"]["cpu_ms"] - snapshots["cold"]["cpu_ms"]),
                leftover_processes=0)


async def trial(rust, sample, plan=None, *, pipe_only=False):
    import asyncio
    import subprocess
    import tempfile

    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env, argv = command(home, rust)
        if plan:
            require(rust and plan in ("single", "batch"), "Choose a Rust test host for plan timings")
            env["VAYUN_BENCH_PLANNER"] = plan
            argv[argv.index(TEST)] = PLAN_TEST
        # stdin/out are explicit pipes in both modes. Avoid creating a hidden
        # console in the paired diagnostic, keeping the same job and counts.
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
                    report = await exercise(process, launch, rust is not None, sample, read_job, plan,
                                            pipe_only=pipe_only, spawned=spawned)
                require(not any(home.iterdir()), "Unexpected worker files")
                return dict(process_create_ms=created, pipe_only=pipe_only, job_at_spawn=spawned,
                            notifications=read_job.notifications(process.pid), **report)
            finally:
                if process.returncode is None:
                    process.kill()
                    await process.wait()
        finally:
            read_job.close()


def main():
    import asyncio
    sys.path[:0] = [str(ROOT / "qa"), str(ROOT)]
    from bench_mcp_handoff import sample

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--reference", action="store_true")
    choice.add_argument("--rust", type=Path, metavar="EXE")
    parser.add_argument("--out", type=Path, help="New JSON report path")
    parser.add_argument("--plan", choices=("single", "batch"), help="Use the synthetic four-input Rust scenario")
    parser.add_argument("--pipe-only", action="store_true", help="Do not allocate a hidden console for this worker")
    args = parser.parse_args()
    require(sys.platform == "win32", "Requires Windows counters")
    variant = args.plan or ("reference" if args.reference else "rust")
    BUILD.mkdir(exist_ok=True)
    path = args.out or BUILD / f"local-visual-{variant}.json"
    preflight_report(path, separate_failure=bool(args.plan))
    fixture()
    data = asyncio.run(trial(args.rust, sample, args.plan, pipe_only=args.pipe_only))
    if data.get("process_check") == "failed":
        path = path.with_suffix(".failed.json")
    with path.open("x", encoding="utf-8") as output:
        json.dump(dict(variant=variant, **data), output, indent=2)
        output.write("\n")
    print(variant, "first ns", data["cold_ns"], "warm median ns", data["warm_median_ns"],
          "warm p95 ns", data["warm_p95_ns"])
    if data.get("process_check") == "failed":
        sys.exit("FAILED process counts. Diagnostic timings only: " + str(data["unexpected_processes"]))


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--worker"]:
            reference()
        else:
            main()
    except JobMismatch as error:
        sys.exit("Unexpected job counters (total, active, terminated, console, finished) " + str(error.args))
    except Exception:
        # No exception text from a payload, subprocess or local profile.
        sys.exit("Offline visual request benchmark failed.")
