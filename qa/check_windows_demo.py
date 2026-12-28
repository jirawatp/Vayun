"""Validate the Windows portable Demo folder. Only --run starts the reviewed offline self-check."""

import argparse
import ctypes as ct
from ctypes import wintypes as win
import json
from mmap import ACCESS_READ, mmap
import os
from pathlib import Path
import re
import stat
from struct import unpack_from
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))  # Also support python -I -B qa/check_windows_demo.py.
from scripts import test_windows as limits

REFERENCE = ROOT / "src-tauri/target/release/vayun-demo.exe"
FILES = {"vayun.exe", "Start-Vayun-Demo.cmd", "README.txt", "LICENSE", "NOTICE", "THIRD_PARTY_LICENSES.txt"}
LAUNCHER = b'@echo off\r\nsetlocal DisableDelayedExpansion\r\nstart "" /d "%~dp0" "%~dp0vayun.exe"\r\n'
REPORT = {"demo": "VAYUN_PORTABLE_RUST_DEMO_V1", "confirmed": 4, "skipped": 2,
          "prompts": 4, "stopped": True, "python": False}
REPORT_LIMIT = 1024


# Independent verification of the PowerShell packager's output.
MARKER = b"VAYUN_PORTABLE_RUST_DEMO_V1"
INSTRUCTIONS = '''Vayun | วายุน

แตก ZIP ทั้งโฟลเดอร์ แล้วเปิด vayun.exe หรือ Start-Vayun-Demo.cmd
กด Ctrl+Shift+Space หรือเปิด Vayun จากไอคอนในถาดระบบ
พิมพ์ข้อความสมมติ เช่น “ส่งออกรายงานตัวอย่าง” เพื่อเล่นตัวอย่างเดิมทุกครั้ง
ลองอนุมัติหรือปฏิเสธการคลิกจำลองทีละขั้น กด Esc สองครั้งเพื่อหยุดงาน
ถ้าอนุมัติทั้งสองครั้งจะเห็น 4 ขั้น ถ้าปฏิเสธทั้งสองครั้งจะเห็น 2 ขั้น
ใช้เฉพาะข้อมูลสมมติ รุ่นนี้ไม่ต้องติดตั้ง Python หรือใส่ API key

Extract the whole archive and open vayun.exe or Start-Vayun-Demo.cmd.
Press Ctrl+Shift+Space or open Vayun from the system tray. Enter a made-up
task to play the same simulated export. Approve both simulated clicks for
four steps or skip both for two. Press Esc twice to stop a running demo.
Use synthetic text only. No Python installation or API key is required.
This Windows x64 development preview uses WebView2. It is unsigned.
'''


def _has_marker(data: mmap) -> bool:
    """Accept the build tag only in mapped read-only data, never in an appended overlay."""
    if data[:2] != b"MZ" or len(data) < 64:
        return False
    pe, = unpack_from("<I", data, 60)
    if pe < 64 or pe + 24 > len(data) or data[pe:pe+4] != b"PE\0\0":
        return False
    machine, sections, header_size, flags = unpack_from("<HH12xHH", data, pe + 4)
    optional = pe + 24
    table = optional + header_size
    if (machine != 0x8664 or flags & 0x2002 != 2 or not 1 <= sections <= 96
            or header_size < 112 or table + 40 * sections > len(data)
            or data[optional:optional+2] != b"\x0b\x02"):
        return False
    image_size, headers = unpack_from("<II", data, optional + 56)
    if not table + sections * 40 <= headers <= len(data):
        return False
    for section in range(table, table + 40 * sections, 40):
        virtual, address, size, offset, kind = unpack_from("<IIII12xI", data, section + 8)
        # Initialized, readable data only. Exclude writable or executable sections.
        if kind & 0xE0000040 != 0x40000040:
            continue
        if offset < headers or offset + size > len(data) or address < headers or address + virtual > image_size:
            continue
        end = offset + min(virtual, size)
        found = data.find(MARKER, offset, end)
        if found >= 0 and not data[found + len(MARKER):found + len(MARKER) + 1].isdigit():
            return True
    return False


def check_demo(executable: Path) -> None:
    """Detect accidental packaging of another binary. This is not signature verification."""
    if executable.is_file() and executable.stat().st_size:
        with executable.open("rb") as source, mmap(source.fileno(), 0, access=ACCESS_READ) as data:
            if _has_marker(data):
                return
    raise ValueError("Expected a Windows x64 executable built with VAYUN_PORTABLE_RUST_DEMO_V1.")


class InvalidDemo(ValueError):
    """Only fixed diagnostics may be shown. Child output and environment details stay private."""


def require(ok, message):
    if not ok:
        raise InvalidDemo(message)


def plain(path, directory=False):
    info = path.lstat()
    require(not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
            "Unexpected Windows reparse point")
    if directory:
        require(stat.S_ISDIR(info.st_mode), "Expected a regular package directory")
    else:
        # Cargo may hard-link its own output from target/release/deps.
        require(stat.S_ISREG(info.st_mode) and (path == REFERENCE or info.st_nlink == 1),
                "Expected a standalone regular file")
        limit = 128 if path.suffix.lower() == ".exe" else 16
        require(0 < info.st_size <= limit * 1024**2, "Empty or oversized package file")


def payload(folder):
    plain(folder, directory=True)
    require({item.name for item in folder.iterdir()} == FILES, "Unexpected portable Demo contents")
    for name in FILES:
        plain(folder / name)
    exe = folder / "vayun.exe"
    try:
        check_demo(exe)
    except ValueError:
        raise InvalidDemo("Missing dedicated Windows Demo build marker") from None
    require((folder / "Start-Vayun-Demo.cmd").read_bytes() == LAUNCHER, "Unexpected Demo launcher")
    readme = INSTRUCTIONS.replace("\n", "\r\n").encode("utf-8-sig")
    require((folder / "README.txt").read_bytes() == readme, "Unexpected Demo instructions")
    for name in ("LICENSE", "NOTICE"):
        require((folder / name).read_bytes() == (ROOT / name).read_bytes(), "Project notice mismatch")
    licenses = (folder / "THIRD_PARTY_LICENSES.txt").read_text(encoding="utf-8")
    require(licenses.startswith("Third-party software in Vayun\n")
            and "Python packages in the agent runtime (" not in licenses, "Wrong notices for the Demo")
    for title in ("Rust crates linked into the app", "npm packages bundled into the app's interface"):
        require(re.search(rf"^{re.escape(title)} \([1-9][0-9]*\)$", licenses, re.M), "Missing licence section")
    return exe


def report(raw):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "Duplicate self-check field")
        return result

    require(len(raw) <= REPORT_LIMIT and len(raw.splitlines()) == 1, "Expected a single line of JSON")
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    # JSON booleans must not compare equal to the integers 0 or 1.
    require(data == REPORT and all(type(data[key]) is type(value) for key, value in REPORT.items()),
            "Unexpected Demo consent, step, stop or runtime result")


def accounting(stats, total):
    require((stats.total, stats.active, stats.terminated) == (total, 1, 0), "Unexpected Demo process activity")


def single_child_job():
    """Join before Popen so the executable cannot create a child even during startup."""
    require(sys.platform == "win32", "The Demo executable requires Windows")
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
    # This one-shot harness owns the job until exit. The outer job retains its CPU and memory limits.
    job = create(None, None)
    rules = limits.Limits()
    rules.flags = limits.JOB_OBJECT_LIMIT_ACTIVE_PROCESS | limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    rules.active_process_limit = 2  # QA harness and one self-check, no drivers or other children.
    configure(job, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(rules), ct.sizeof(rules))
    assign(job, current())

    def check(total):
        stats = limits.Accounting()
        query(job, 1, ct.byref(stats), ct.sizeof(stats), None)
        accounting(stats, total)

    check(1)
    return check


def environment(home):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE") if key in os.environ}
    env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
    env.update(dict.fromkeys(("HOME", "USERPROFILE", "TEMP", "TMP", "VAYUN_HOME", "APPDATA", "LOCALAPPDATA"), str(home)))
    return env


def run(exe):
    # A marker identifies a build flavour. Only execute a copy of the local reviewed build.
    plain(REFERENCE)
    with REFERENCE.open("rb") as reference, exe.open("rb") as packaged:
        while True:
            chunk = reference.read(256 * 1024)
            require(chunk == packaged.read(256 * 1024), "Expected a copy of the local Demo build")
            if not chunk:
                break
    check = single_child_job()
    with tempfile.TemporaryDirectory() as temp:
        home = Path(temp)
        with subprocess.Popen(
                [str(exe), "--check-demo"], cwd=home, env=environment(home), stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=subprocess.CREATE_NO_WINDOW) as child:
            try:
                # A valid answer fits in one pipe buffer. A noisy or stalled child hits the deadline.
                require(child.wait(timeout=60) == 0, "Demo failed")
                check(2)
                require(not child.stderr.read(1), "Unexpected Demo diagnostics")
                report(child.stdout.read(REPORT_LIMIT + 1))
            finally:
                if child.poll() is None:
                    child.kill()
        require(not any(home.iterdir()), "The offline self-check left profile or task data behind")


def main(args=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--run", action="store_true", help="Run one reviewed local Demo self-check on Windows")
    options = parser.parse_args(args)
    exe = payload(options.folder.absolute())
    if options.run:
        run(exe)
        print("Demo self-check passed with consent, refusal, stop and no child processes.")
    else:
        print("Demo package passed static checks. No executable was started.")


if __name__ == "__main__":
    try:
        main()
    except InvalidDemo as error:
        sys.exit(str(error))
    except subprocess.TimeoutExpired:
        sys.exit("The Demo self-check timed out.")
    except (OSError, ValueError):
        # Never reflect arbitrary child output or paths from a malformed payload.
        sys.exit("Portable Demo validation failed.")
