"""One cold process and 31 warm reads, synthetic Private mode app catalogue only.

The baseline uses the checkout running_names and the candidate uses the native
parser under the Rust test harness. Neither starts the Windows driver. Execute
each separately under the Windows job limiter, with a pause between them.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from time import perf_counter_ns

from bench_mcp_handoff import sample

ROOT = Path(__file__).resolve().parents[1]
BRIDGE = ROOT / "src-tauri/target/release/bridge"

REFERENCE = (ROOT / "qa/picker_reference.py").read_text(encoding="utf8")


def fixture():
    items = [dict(id=str(i), isRunning=i % 4 != 1, displayName=f"สมุด {i % 63}",
                  path=None, identifier=None) for i in range(192)]
    names = list(dict.fromkeys(e["displayName"] for e in items if e["isRunning"]))
    return json.dumps(dict(platform="windows", session="synthetic", kind="applications",
                           applications=items, stopReasons=[])).encode() + b"\n", names


def read(process, expected, count):
    for _ in range(16):
        line = process.stdout.readline(64 * 1024)
        if not line:
            break
        if b"PICKER_RESULT " in line:
            stamp = perf_counter_ns()
            result = json.loads(line.split(b"PICKER_RESULT ", 1)[1])
            if result["names"] != expected or len(result["times"]) != count:
                raise RuntimeError("Unexpected app names or sample count")
            return stamp, result["times"]
    raise RuntimeError("Missing synthetic result")


def run(home, rust, reference):
    data, names = fixture()
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "PATH") if key in os.environ}
    env.update(dict.fromkeys(("HOME", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "TEMP", "TMP"), str(home)))
    if rust:
        exe = rust.resolve(strict=True)
        if not exe.name.startswith("vayun_lib-") or exe.suffix != ".exe":
            raise ValueError("Expected a Windows release library test binary")
        if reference:
            env["VAYUN_PICKER_REFERENCE"] = "1"
        cmd = [str(exe), "--ignored", "--test-threads=1", "--nocapture",
               "running_apps::windows::measure_offline_picker"]
    else:
        cmd = [str(BRIDGE / "runtime/python.exe"), "-I", "-B", "-c", REFERENCE, str(ROOT / "bridge")]
    launch = perf_counter_ns()
    with subprocess.Popen(cmd, env=env, cwd=home, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as p:
        try:
            # The Rust path runs inside the existing desktop. Time the request
            # from a ready worker as well as from cold process creation. The
            # baseline starts its interpreter for each app-list request.
            idle = None
            request = ready = launch
            if rust:
                for _ in range(12):
                    line = p.stdout.readline(4096)
                    if not line:
                        raise RuntimeError("No ready message from the Rust test")
                    if b"PICKER_READY" in line:
                        break
                else:
                    raise RuntimeError("Unexpected test framing")
                ready = perf_counter_ns()
                idle, _ = sample({p.pid: None})
                request = perf_counter_ns()
            p.stdin.write(data)
            p.stdin.flush()
            cold, first = read(p, names, 1)
            initial, roots = sample({p.pid: None})
            p.stdin.write(b"next\n")
            p.stdin.flush()
            _, warm = read(p, names, 31)
            final, _ = sample(roots)
            # Windows may provide a dedicated console host for a hidden process.
            # Include it in the totals, just as in bench_native_agent.
            if any(s["processes"] != 1 + s["console"] + int(reference) or s["python"] != int(not rust or reference)
                   for s in (initial, final)):
                raise RuntimeError("Unexpected child process")
            p.stdin.write(b"next\n")
            p.stdin.flush()
            if p.wait(15) or sample(roots)[0]["processes"]:
                raise RuntimeError("Unclean shutdown")
        finally:
            if p.poll() is None:
                p.kill()
    return dict(route="hosted-python" if reference else "rust" if rust else "python", apps=192, names=len(names), first_ns=first[0],
                request_through_first_ns=cold - request, idle=idle,
                launch_to_ready_ns=ready - launch if rust else None,
                launch_through_first_ns=(ready - launch) + (cold - request), warm_ns=warm, median_ns=sorted(warm)[15],
                p95_ns=sorted(warm)[29], after_first=initial, after_warm=final)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--python", action="store_true")
    group.add_argument("--rust", type=Path)
    group.add_argument("--reference", type=Path, help="Use the same Rust host plus the staged Python child")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
        print(json.dumps(run(Path(tmp), args.rust or args.reference, args.reference is not None), indent=2))
