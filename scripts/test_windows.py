"""Run Vayun's Windows test suites serially in a resource-limited job."""

import argparse
import ctypes as ct
from ctypes import wintypes as win
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
CPU_PERCENT = 25
MEMORY_MIB = 4096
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
    limits.flags = (JOB_OBJECT_LIMIT_JOB_MEMORY | JOB_OBJECT_LIMIT_PRIORITY_CLASS
                    | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
    limits.priority_class = subprocess.BELOW_NORMAL_PRIORITY_CLASS
    limits.job_memory = MEMORY_MIB * 1024**2
    cpu = CpuRate(JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                  CPU_PERCENT * 100)
    configure(job, EXTENDED_LIMIT_INFORMATION, ct.byref(limits), ct.sizeof(limits))
    configure(job, CPU_RATE_CONTROL_INFORMATION, ct.byref(cpu), ct.sizeof(cpu))
    assign(job, current())
    print(f"Windows test job: CPU <= {CPU_PERCENT}%, committed memory <= {MEMORY_MIB} MiB",
          flush=True)

    def peak_mib():
        query(job, EXTENDED_LIMIT_INFORMATION, ct.byref(limits), ct.sizeof(limits), None)
        return limits.peak_job_memory / 1024**2

    return peak_mib


def suites():
    python = str(ROOT / "bridge/.venv/Scripts/python.exe")
    manifest = ["--locked", "--manifest-path", "src-tauri/Cargo.toml"]
    return {
        "ui": [["npm.cmd", "run", "typecheck"], ["npm.cmd", "run", "test", "--", "--maxWorkers=1"]],
        "rust": [["cargo", "test", *manifest, "--no-fail-fast", "--", "--test-threads=1"],
                 ["cargo", "clippy", *manifest, "--", "-D", "warnings"]],
        "bridge": [[python, "-m", "pytest", "-q", "-m", "not live", "bridge/tests"]],
        "scripts": [[python, "-m", "unittest", "discover", "-s", "scripts/tests"]],
    }


def main():
    groups = suites()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", nargs="?", default="all", choices=["all", *groups])
    args = parser.parse_args()
    peak = limit_process_tree()
    os.chdir(ROOT)
    (ROOT / "dist").mkdir(exist_ok=True)
    os.environ.update(CARGO_BUILD_JOBS="1", RUST_TEST_THREADS="1", VAYUN_LIVE="0", OPENSKYDIVE_LIVE="0")
    try:
        for name, commands in groups.items():
            if args.suite in ("all", name):
                for command in commands:
                    print("Running", subprocess.list2cmdline(command), flush=True)
                    code = subprocess.call(command)
                    if code:
                        return code
    finally:
        print(f"Peak job memory: {peak():.1f} MiB", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
