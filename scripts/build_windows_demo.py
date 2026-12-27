"""Package the dedicated Windows x64 Rust demo. Python is only a build tool."""

import argparse
from mmap import ACCESS_READ, mmap
import os
from pathlib import Path
import shutil
from struct import unpack_from
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
if __package__:
    from . import check_windows_paths
else:
    # The documented isolated (-I) invocation omits the script directory.
    sys.path.insert(0, str(ROOT / "scripts"))
    import check_windows_paths


MARKER = b"VAYUN_PORTABLE_RUST_DEMO_V1"
FILES = {"vayun.exe", "Start-Vayun-Demo.cmd", "README.txt", "LICENSE", "NOTICE", "THIRD_PARTY_LICENSES.txt"}
LAUNCHER = r'''@echo off
setlocal DisableDelayedExpansion
start "" /d "%~dp0" "%~dp0vayun.exe"
'''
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


def _notices(output: Path) -> None:
    subprocess.run([
        sys.executable, "-I", "-B", "scripts/third_party_licenses.py", "--out", output,
        "--standard-texts", "scripts/license-texts", "--overrides", "scripts/license-overrides.json",
        "--adapted", "scripts/adapted-code.json", "--cargo-manifest", "src-tauri/Cargo.toml",
        "--rust-target", "x86_64-pc-windows-msvc", "--node-root", ".", "--no-python",
    ], cwd=ROOT, check=True)


def build(destination: Path) -> None:
    if sys.platform != "win32":
        raise SystemExit("Build this preview on Windows.")
    release = ROOT / "src-tauri/target/release"
    source = release / "vayun-demo.exe"
    ordinary = release / "vayun.exe"
    if (not source.is_file() or source.is_symlink()
            or (ordinary.is_file() and source.samefile(ordinary))):
        raise SystemExit("Build the dedicated Windows release binary vayun-demo.exe first.")
    destination = destination.absolute()
    if os.path.lexists(destination):
        raise FileExistsError("Choose an unused destination for the portable demo.")
    destination.parent.mkdir(parents=True, exist_ok=True)
    # Check the actual copy. Publish only when the notices and all checks succeed.
    with tempfile.TemporaryDirectory(prefix=".vayun-demo-", dir=destination.parent) as temp:
        stage = Path(temp) / "preview"
        stage.mkdir()
        executable = stage / "vayun.exe"
        shutil.copyfile(source, executable)
        check_demo(executable)
        check_windows_paths.check(executable)
        (stage / "Start-Vayun-Demo.cmd").write_text(LAUNCHER, encoding="ascii", newline="\r\n")
        (stage / "README.txt").write_text(INSTRUCTIONS, encoding="utf-8-sig", newline="\r\n")
        for name in ("LICENSE", "NOTICE"):
            shutil.copyfile(ROOT / name, stage / name)
        _notices(stage / "THIRD_PARTY_LICENSES.txt")
        entries = list(stage.iterdir())
        if ({p.name for p in entries} != FILES
                or any(p.is_symlink() or not p.is_file() or not p.stat().st_size for p in entries)):
            raise ValueError("The portable demo contains unexpected or incomplete files.")
        stage.rename(destination)
    print(f"Scripted preview ready in {destination}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="New folder for the preview")
    try:
        build(parser.parse_args().destination)
    except (FileExistsError, ValueError) as error:
        raise SystemExit(str(error)) from None
