"""Make a portable preview from a built Vayun executable and a clean uv-managed CPython 3.12."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
LAUNCHER = r'''@echo off
setlocal DisableDelayedExpansion
if not defined LOCALAPPDATA exit /b 1
set "VAYUN_HOME=%LOCALAPPDATA%\Vayun-Demo"
set "VAYUN_BRIDGE_DIR=%~dp0bridge"
set "VAYUN_FAKE=1"
set "VAYUN_TASK_POLICY=demo-only"
set "VAYUN_MCP_FILE="
set "VAYUN_RECORDING="
if exist "%VAYUN_BRIDGE_DIR%\.venv" exit /b 1
if not exist "%VAYUN_BRIDGE_DIR%\runtime\python.exe" exit /b 1
if not exist "%VAYUN_BRIDGE_DIR%\openskydive_bridge\__main__.py" exit /b 1
start "" /d "%~dp0bridge" "%~dp0vayun.exe"
'''
INSTRUCTIONS = '''Vayun | วายุน

แตก ZIP ทั้งโฟลเดอร์ แล้วเปิด Start-Vayun-Demo.cmd
กด Ctrl+Shift+Space หรือเปิด Vayun จากไอคอนในถาดระบบ
พิมพ์ข้อความสมมติ เช่น “ส่งออกรายงานตัวอย่าง” เพื่อเล่นตัวอย่างเดิมทุกครั้ง
ลองอนุมัติหรือปฏิเสธทีละขั้น กด Esc สองครั้งเพื่อหยุดงาน
โปรดใช้ข้อมูลจำลองเท่านั้น คงโหมด Demo ไว้ และไม่ตั้งค่าบัญชี ไมโครโฟน หรือบริการอื่น
ค่าตั้งของตัวอย่างอยู่ที่ %LOCALAPPDATA%\\Vayun-Demo

Extract the whole archive and use Start-Vayun-Demo.cmd. Use synthetic text only.
Leave Demo selected. Keep voice and external services off. Do not add credentials.
The export is simulated. The bridge has no desktop driver or model dependencies.
The application still includes normal settings and network features. This is a local,
unsigned development preview. It does not isolate files or network access.
'''
GUARD = '''"""Entry point of the scripted preview only."""
import sys

if "--fake" not in sys.argv[1:] or any(arg.startswith("--no") for arg in sys.argv[1:]):
    sys.exit("This preview runs only Demo with confirmation enabled.")
sys.argv.append("--confirm-all")

'''


def build(destination: Path) -> None:
    if sys.platform != "win32" or sys.version_info[:2] != (3, 12) or sys.prefix != sys.base_prefix:
        raise SystemExit("Use a clean, uv-managed CPython 3.12 on Windows, outside a virtual environment.")
    base = Path(sys.base_prefix)
    release = ROOT / "src-tauri/target/release"
    if not (release / "vayun.exe").is_file():
        raise SystemExit("Build the Windows release executable first.")
    subprocess.run([sys.executable, "-I", "-B", "scripts/check_windows_paths.py", release / "vayun.exe"],
                   cwd=ROOT, check=True)
    destination.mkdir(parents=True, exist_ok=False)
    (destination / "Start-Vayun-Demo.cmd").write_text(LAUNCHER, encoding="ascii", newline="\r\n")
    (destination / "README.txt").write_text(INSTRUCTIONS, encoding="utf-8-sig")
    for name in ("LICENSE", "NOTICE"):
        shutil.copy2(ROOT / name, destination)
    shutil.copy2(release / "vayun.exe", destination)
    runtime = destination / "bridge/runtime"
    runtime.mkdir(parents=True)
    for name in ("python.exe", "python3.dll", "python312.dll", "vcruntime140.dll", "vcruntime140_1.dll", "LICENSE.txt"):
        shutil.copy2(base / name, runtime)
    # No site packages, home directory, local checkout or PYTHONPATH on sys.path.
    (runtime / "python312._pth").write_text("Lib\nDLLs\n..\n", encoding="ascii")
    exclude = shutil.ignore_patterns("site-packages", "__pycache__", "*.pyc", "test", "tests", "idlelib",
                                     "ensurepip", "tkinter", "turtledemo", "venv", "_tkinter.pyd", "tcl*.dll", "tk*.dll")
    for folder in ("DLLs", "Lib"):
        shutil.copytree(base / folder, runtime / folder, ignore=exclude)
    module = destination / "bridge/openskydive_bridge"
    module.mkdir()
    source = ROOT / "bridge/openskydive_bridge"
    for path in [*source.glob("*.py"), source / "providers.json"]:
        if path.name in {"running_apps.py", "voice_models.py"}:
            continue
        if path.name == "__main__.py":
            (module / path.name).write_text(GUARD + path.read_text(encoding="utf-8"), encoding="utf-8")
        else:
            shutil.copy2(path, module / path.name)
    subprocess.run([
        sys.executable, "-I", "-B", "scripts/third_party_licenses.py", "--out", destination / "THIRD_PARTY_LICENSES.txt",
        "--standard-texts", "scripts/license-texts", "--overrides", "scripts/license-overrides.json",
        "--adapted", "scripts/adapted-code.json", "--cargo-manifest", "src-tauri/Cargo.toml",
        "--rust-target", "x86_64-pc-windows-msvc", "--node-root", ".", "--no-python",
    ], cwd=ROOT, check=True)
    env = {name: os.environ[name] for name in ("SystemRoot", "WINDIR", "PATH")}
    python = runtime / "python.exe"
    subprocess.run([python, "-B", "-c", "import importlib.util as u; "
                    "assert not any(u.find_spec(n) for n in ('computer_use','openjiuwen','PIL','orjson','filelock'))"],
                   cwd=module.parent, env=env, check=True)
    for arguments in ([], ["--fake", "--no-confirm"], ["--fake", "--no"]):
        denied = subprocess.run([python, "-B", "-s", "-E", "-m", "openskydive_bridge", *arguments],
                                cwd=module.parent, capture_output=True, env=env, timeout=10)
        if denied.returncode == 0 or b"only Demo" not in denied.stderr:
            raise RuntimeError("Expected the portable bridge to enforce Demo and confirmation")
    subprocess.run([sys.executable, "-I", "-B", "qa/check_windows_demo.py", str(module.parent)], cwd=ROOT, check=True)
    print(f"Scripted preview ready in {destination}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="New folder for the preview")
    build(parser.parse_args().destination.resolve())
