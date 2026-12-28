"""Run Vayun's Windows test suites serially in a resource-limited job."""

import argparse
import ctypes as ct
from ctypes import wintypes as win
import os
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CPU_PERCENT = 10
# Allow for Windows job accounting granularity below the 2 GiB ceiling.
MEMORY_MIB = 1920
MAX_PROCESSES = 32
MAX_SECONDS = 900
JOB_OBJECT_LIMIT_ACTIVE_PROCESS = 0x8
JOB_OBJECT_LIMIT_PRIORITY_CLASS = 0x20
JOB_OBJECT_LIMIT_JOB_MEMORY = 0x200
JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x2000
JOB_OBJECT_CPU_RATE_CONTROL_ENABLE = 1
JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP = 4
EXTENDED_LIMIT_INFORMATION = 9
CPU_RATE_CONTROL_INFORMATION = 15


class Limits(ct.Structure):
    """JOBOBJECT_EXTENDED_LIMIT_INFORMATION, including basic limits and IO_COUNTERS."""

    _fields_ = [
        ("times", ct.c_longlong * 2), ("flags", win.DWORD),
        ("min_working_set", ct.c_size_t), ("max_working_set", ct.c_size_t),
        ("active_process_limit", win.DWORD), ("affinity", ct.c_size_t),
        ("priority_class", win.DWORD), ("scheduling_class", win.DWORD),
        ("io_counters", ct.c_ulonglong * 6),
        ("process_memory", ct.c_size_t), ("job_memory", ct.c_size_t),
        ("peak_process_memory", ct.c_size_t), ("peak_job_memory", ct.c_size_t),
    ]


class CpuRate(ct.Structure):
    _fields_ = [("flags", win.DWORD), ("rate", win.DWORD)]


class Accounting(ct.Structure):
    """JOBOBJECT_BASIC_ACCOUNTING_INFORMATION. CPU times include exited children."""

    _fields_ = [("user", ct.c_longlong), ("kernel", ct.c_longlong),
                ("period", ct.c_longlong * 2), ("faults", win.DWORD), ("total", win.DWORD),
                ("active", win.DWORD), ("terminated", win.DWORD)]


class Performance(ct.Structure):
    """PERFORMANCE_INFORMATION returned by GetPerformanceInfo."""

    _fields_ = [("size", win.DWORD), ("commit", ct.c_size_t), ("limit", ct.c_size_t),
                ("peak", ct.c_size_t), ("physical", ct.c_size_t), ("available", ct.c_size_t),
                ("cache", ct.c_size_t), ("kernel", ct.c_size_t * 3), ("page", ct.c_size_t),
                ("handles", win.DWORD), ("processes", win.DWORD), ("threads", win.DWORD)]


def pressure(available_mib, commit_mib, limit_mib):
    if available_mib < 2048:
        return "Less than 2 GiB of physical memory available"
    if limit_mib - commit_mib < 3072 or commit_mib >= 0.85 * limit_mib:
        return "Insufficient system commit headroom"
    return None


def _checked(value, _function, _arguments):
    if not value:
        raise ct.WinError(ct.get_last_error())
    return value


def _bind(api, name, result, *types):
    fn = getattr(api, name)
    fn.argtypes, fn.restype, fn.errcheck = types, result, _checked
    return fn


def limit_process_tree():
    """Join the job before launching children. Abort if Windows cannot apply either cap."""
    if sys.platform != "win32":
        raise SystemExit("This runner requires Windows. Use scripts/test.sh on Unix.")
    api = ct.WinDLL("kernel32", use_last_error=True)
    ptr, handle, uint = ct.c_void_p, win.HANDLE, win.DWORD
    create = _bind(api, "CreateJobObjectW", handle, ptr, win.LPCWSTR)
    configure = _bind(api, "SetInformationJobObject", win.BOOL, handle, ct.c_int, ptr, uint)
    assign = _bind(api, "AssignProcessToJobObject", win.BOOL, handle, handle)
    current = _bind(api, "GetCurrentProcess", handle)
    query = _bind(api, "QueryInformationJobObject", win.BOOL, handle, ct.c_int, ptr, uint, ptr)

    # Keep the handle in the runner only, until it exits. Child processes inherit job membership.
    job = create(None, None)
    limits = Limits()
    limits.flags = (JOB_OBJECT_LIMIT_JOB_MEMORY | JOB_OBJECT_LIMIT_PRIORITY_CLASS | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
    limits.active_process_limit = MAX_PROCESSES
    limits.priority_class = subprocess.BELOW_NORMAL_PRIORITY_CLASS
    limits.job_memory = MEMORY_MIB * 1024**2
    cpu = CpuRate(JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                  CPU_PERCENT * 100)
    configure(job, EXTENDED_LIMIT_INFORMATION, ct.byref(limits), ct.sizeof(limits))
    configure(job, CPU_RATE_CONTROL_INFORMATION, ct.byref(cpu), ct.sizeof(cpu))
    assign(job, current())
    print(f"Windows test job: CPU <= {CPU_PERCENT}%, committed memory <= {MEMORY_MIB} MiB, "
          f"processes <= {MAX_PROCESSES}",
          flush=True)

    def peak_mib():
        measured = Limits()
        query(job, EXTENDED_LIMIT_INFORMATION, ct.byref(measured), ct.sizeof(measured), None)
        return measured.peak_job_memory / 1024**2

    def accounting():
        stats = Accounting()
        query(job, 1, ct.byref(stats), ct.sizeof(stats), None)
        return stats.active, (stats.user + stats.kernel) / 10_000_000

    peak_mib.accounting = accounting
    return peak_mib


def run_guarded(command, peak, label="check"):
    """Enforce a deadline even if creating the child stalls. Only the runner owns the job handle."""
    read = _bind(ct.WinDLL("psapi", use_last_error=True), "GetPerformanceInfo", win.BOOL,
                 ct.POINTER(Performance), win.DWORD)
    path = ROOT / "build" / "windows-test-resources.csv"
    path.parent.mkdir(exist_ok=True)
    if path.exists() and path.stat().st_size >= 512 * 1024:
        path.replace(path.with_suffix(".previous.csv"))
    done = threading.Event()
    started = time.monotonic()

    def sample(state):
        perf = Performance()
        read(ct.byref(perf), ct.sizeof(perf))
        free, used, limit = (count * perf.page // 1024**2 for count in (perf.available, perf.commit, perf.limit))
        elapsed = time.monotonic() - started
        active, cpu = peak.accounting()
        reason = "Command timed out" if elapsed >= MAX_SECONDS else pressure(free, used, limit)
        if reason:
            state = "stopped"
        with path.open("a", encoding="ascii") as stream:
            if stream.tell() == 0:
                stream.write("local_time,suite,state,elapsed_s,job_processes,job_cpu_s,job_peak_mib,"
                             "free_mib,commit_mib,limit_mib,system_processes,system_threads,system_handles\n")
            stream.write(f"{time.strftime('%Y-%m-%dT%H:%M:%S')},{label},{state},{elapsed:.1f},{active},"
                         f"{cpu:.2f},{peak():.1f},{free},{used},{limit},"
                         f"{perf.processes},{perf.threads},{perf.handles}\n")
        if reason:
            raise SystemExit(reason)

    def watch():
        while not done.wait(5):
            try:
                sample("running")
            except (Exception, SystemExit) as error:
                # Closing the last job handle ends this runner's descendants, including a hung compiler.
                print("Stopping the test job:", error, file=sys.stderr, flush=True)
                os._exit(124)

    sample("start")
    worker = threading.Thread(target=watch, daemon=True)
    worker.start()
    try:
        result = subprocess.call(command)
    finally:
        done.set()
        worker.join()
    sample("failed" if result else "passed")
    return result


def suites():
    python = str(ROOT / "bridge/.venv/Scripts/python.exe")
    manifest = ["--locked", "--manifest-path", "src-tauri/Cargo.toml"]
    native = ["--features", "native-runtime"]
    vision = ["--locked", "--manifest-path", "native/vision/Cargo.toml", "--target-dir", "build/vision"]
    return {
        "ui": [["npm.cmd", "run", "typecheck"], ["npm.cmd", "run", "test", "--", "--maxWorkers=1"]],
        "rust": [["cargo", "test", *manifest, "--no-fail-fast", "--", "--test-threads=1"],
                 ["cargo", "clippy", *manifest, "--", "-D", "warnings"],
                 ["cargo", "test", *vision, "--lib", "--", "--test-threads=1"],
                 ["cargo", "clippy", *vision, "--tests", "--", "-D", "warnings"]],
        # The app that ships on Windows. Tests that need the desktop for themselves skip themselves here.
        "rust-native": [["cargo", "test", *manifest, *native, "--lib", "--test", "mcp_mode", "--no-fail-fast",
                         "--", "--test-threads=1"],
                        ["cargo", "clippy", *manifest, *native, "--tests", "--", "-D", "warnings"]],
        "bridge": [[python, "-m", "pytest", "-q", "-m", "not live", "bridge/tests"]],
        "scripts": [[python, "-m", "unittest", "discover", "-s", "scripts/tests"]],
    }


def release_sample_commands(through="drive", launcher=False):
    """Pace all launches, including the interval between scenarios."""
    python = str(ROOT / "bridge/.venv/Scripts/python.exe")
    binary = "vayun-mcp.exe" if launcher else "vayun.exe"
    yield [python, "-I", "-B", "qa/profile_mcp_release.py", f"src-tauri/target/release/{binary}", "--through", through]


def stays_in_job(command):
    """Refuse PowerShell from the Microsoft Store. Windows starts it outside the job, where no limit applies."""
    shell = shutil.which("pwsh") if command[0] == "pwsh" else None
    if shell and "\\windowsapps\\" in shell.lower():
        raise SystemExit("PowerShell 7 from the Microsoft Store leaves the job and its limits. "
                         "Put another PowerShell 7 first in PATH, see native/guard/README.md.")


def native_commands(through, *, launcher=False, stress=False):
    """Build one Rust binary. Only explicit stress runs use the high-launch-count tools."""
    shell = ["pwsh", "-NoProfile", "-NonInteractive", "-File"]
    if launcher:
        manifest = ["--locked", "--manifest-path", "src-tauri/Cargo.toml", "--features", "mcp-launcher"]
        yield ["cargo", "test", *manifest, "--lib", "--no-fail-fast", "--", "--test-threads=1"]
        yield ["cargo", "clippy", *manifest, "--", "-D", "warnings"]
        yield [*shell, "scripts/build-windows-mcp.ps1"]
    else:
        yield [*shell, "scripts/build-windows-app.ps1"]
    if not stress:
        yield from release_sample_commands(through, launcher)
        return

    python = str(ROOT / "bridge/.venv/Scripts/python.exe")
    binary = "vayun-mcp.exe" if launcher else "vayun.exe"
    exe = f"src-tauri/target/release/{binary}"
    modes = ("handoff", "drive", "decision")
    groups = modes[:modes.index(through) + 1]
    for group in groups:
        flags = ["--native"] if group == "handoff" else []
        yield [python, "-I", "-B", f"qa/check_mcp_{group}.py", exe, *flags]
    for group in groups:
        yield [python, "-I", "-B", f"qa/bench_mcp_{group}.py", exe, "--native"]
    for group in reversed(groups):
        yield [python, "-I", "-B", f"qa/compare_mcp_{group}.py"]


def native_stage_commands():
    """Opt-in offline build of the isolated package. Never launch a client or install it."""
    yield ["pwsh", "-NoProfile", "-NonInteractive", "-File", "scripts/build-windows-native-runtime.ps1",
           "-UseReleaseCache"]


def profiler_build_commands():
    """Only build the instrumented launcher. Do not start any MCP process."""
    yield ["pwsh", "-NoProfile", "-NonInteractive", "-File", "scripts/build-windows-mcp.ps1", "-Profiler"]


def call_command(prior, candidate, instrumented=False):
    """Compare two existing native builds with a gap between client launches."""
    python = str(ROOT / "bridge/.venv/Scripts/python.exe")
    return [python, "-I", "-B", "qa/profile_mcp_calls.py", str(prior), str(candidate),
            *(["--instrumented"] if instrumented else [])]


def main():
    groups = suites()
    builds = ("handoff", "drive", "decision", "launcher")
    releases = {"profiler-build": profiler_build_commands, "release-sample": release_sample_commands,
                "native-stage": native_stage_commands}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", nargs="?", default="all", choices=["all", "calls", *builds, *releases, *groups])
    parser.add_argument("--prior", type=Path, help="Previous standalone Rust launcher for the calls suite")
    parser.add_argument("--candidate", type=Path, help="New standalone Rust launcher for the calls suite")
    parser.add_argument("--instrumented", action="store_true", help="Require two Rust profiler builds for calls")
    parser.add_argument("--stress", action="store_true",
                        help="Run full unpaced MCP wire and benchmark suites against archived Python results")
    args = parser.parse_args()
    if args.stress and args.suite not in builds:
        parser.error("--stress requires handoff, drive, decision or launcher")
    if args.suite == "calls":
        if not args.prior or not args.candidate:
            parser.error("calls requires --prior and --candidate")
        groups = {"calls": [call_command(args.prior.resolve(strict=True), args.candidate.resolve(strict=True),
                                          args.instrumented)]}
    elif args.prior or args.candidate or args.instrumented:
        parser.error("--prior, --candidate and --instrumented are only for calls")
    elif args.suite in builds:
        launcher = args.suite == "launcher"
        groups = {args.suite: native_commands("decision" if launcher else args.suite,
                                             launcher=launcher, stress=args.stress)}
    elif args.suite in releases:
        groups = {args.suite: releases[args.suite]()}
    peak = limit_process_tree()
    if args.suite == "launcher":
        os.environ.update(CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")
    os.chdir(ROOT)
    (ROOT / "dist").mkdir(exist_ok=True)
    os.environ.update(CARGO_BUILD_JOBS="1", RUST_TEST_THREADS="1", VAYUN_LIVE="0", OPENSKYDIVE_LIVE="0")
    try:
        for name, commands in groups.items():
            if args.suite in ("all", name):
                for command in commands:
                    stays_in_job(command)
                    print("Running", subprocess.list2cmdline(command), flush=True)
                    code = run_guarded(command, peak, name)
                    if code:
                        return code
    finally:
        print(f"Peak job memory: {peak():.1f} MiB", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
