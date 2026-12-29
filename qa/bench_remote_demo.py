"""One isolated Windows Demo desktop and one Handoff stdio process per run.

Use reviewed release binaries. Space independent runs by at least 31 seconds.
The cold desktop and MCP timers exclude the deliberate gap between launches.
These are end-to-end Demo timings. The Python Demo includes a one-second
delay per allowed read. For zero-delay bridge comparisons use bench_native_agent.
"""

import argparse
import asyncio
import ctypes as ct
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter, time_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "qa"), str(ROOT / "scripts")]
import test_windows as limits
from bench_mcp_handoff import launch, sample

WINDOWS = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "COMSPEC", "TEMP", "TMP", "APPDATA", "LOCALAPPDATA", "USERPROFILE",
           "PATH", "PROCESSOR_ARCHITECTURE", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "COMMONPROGRAMFILES",
           "PATHEXT", "PSMODULEPATH", "NUMBER_OF_PROCESSORS", "PUBLIC", "USERNAME", "COMPUTERNAME")

MODEL = {"provider": "demo", "model": "scripted"}
STEPS = ["Reading the window", "Opening the File menu", "Clicking Export", "Checking the saved file"]
# The two previews are displayed, but only the reads count as completed.
DEMO_COUNTS = {"Finished 2 of 4 steps": 2}
GOAL = "Preview only the four scripted Demo steps. Do nothing on the computer."
WARM = 8


def require(ok, message):
    if not ok:
        raise ProbeFailure(message)


class ProbeFailure(Exception):
    """Only fixed, non-sensitive diagnostics may be displayed."""


def environment(folder):
    """What Windows itself needs and a profile in this folder. No key, proxy or Vayun switch of the person's."""
    env = {name: value for name, value in os.environ.items() if name.upper() in WINDOWS}
    return dict(env, VAYUN_NATIVE_DRIVE="1", VAYUN_HOME=str(folder), VAYUN_MCP_FILE=str(folder / "mcp.json"),
                WEBVIEW2_USER_DATA_FOLDER=str(folder / "webview"))


def guard(cpu_percent=limits.CPU_PERCENT):
    """The limits of a Windows test for this process and all it starts. Only the CPU cap can be another one."""
    # Do not nest another CPU quota under an already capped test runner.
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    cpu, job = limits.CpuRate(), limits.Limits()
    query = kernel.QueryInformationJobObject
    hard = limits.JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | limits.JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP
    capped = (query(None, limits.CPU_RATE_CONTROL_INFORMATION, ct.byref(cpu), ct.sizeof(cpu), None)
              and query(None, limits.EXTENDED_LIMIT_INFORMATION, ct.byref(job), ct.sizeof(job), None)
              and cpu.flags & hard == hard and 0 < cpu.rate <= 1000
              and job.flags & limits.JOB_OBJECT_LIMIT_JOB_MEMORY and 0 < job.job_memory <= 2 * 1024**3
              and job.flags & limits.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
    require(not capped or cpu_percent == limits.CPU_PERCENT, "This window already has the CPU cap. Use a new one")
    if not capped:
        limits.limit_process_tree(cpu_percent)


def headroom():
    info = limits.Performance()
    require(ct.WinDLL("psapi").GetPerformanceInfo(ct.byref(info), ct.sizeof(info)), "Memory check failed")
    mib = info.page / 1024**2
    require(not limits.pressure(info.available * mib, info.commit * mib, info.limit * mib),
            "Insufficient memory headroom")


def ms(start):
    return round((perf_counter() - start) * 1000, 4)


def check_profile(folder, env):
    settings = json.loads((folder / "settings.json").read_text(encoding="utf-8"))
    require(env.get("VAYUN_FAKE") == "1" and env["VAYUN_HOME"] == str(folder)
            and env["VAYUN_MCP_FILE"] == str(folder / "mcp.json")
            and settings["model"] == MODEL and settings["mode"] == "dry"
            and settings["mcpEnabled"] is True and settings["confirmAll"] is True
            and settings["backgroundInput"] is False and settings.get("localDecisionModel", False) is False,
            "Expected the isolated scripted Demo in dry mode")


async def snapshot(roots):
    # WebView helper processes can exit during Windows process enumeration.
    for attempt in range(3):
        try:
            counters, live = sample(roots, driver_counts=True)
            roots.update(live)
            require(not any(counters[k] for k in ("driver", "capture_helper", "session_helper")),
                    "Unexpected desktop driver in Demo")
            return counters
        except OSError:
            if attempt == 2:
                raise
            await asyncio.sleep(.1)


async def trial(folder, exe, mcp, native, expect_native):
    settings = dict(model=MODEL, mode="dry", mcpEnabled=True, mcpApprovals=False, setupSeen=True,
                    showMascot=False, checkUpdates=False, backgroundInput=False, keepHistory=False,
                    confirmRisky=True, confirmAll=True, pauseOnInput=True, localDecisionModel=False,
                    micOn=False, voiceOn=False, shortcuts={"toggle": "Ctrl+Alt+Shift+F10"})
    (folder / "settings.json").write_text(json.dumps(settings), encoding="utf-8")
    env = environment(folder)
    env.update(VAYUN_FAKE="1", VAYUN_BRIDGE_DIR=str(exe.parent / "bridge"), OTEL_SDK_DISABLED="true",
               TEMP=str(folder), TMP=str(folder), PYTHONDONTWRITEBYTECODE="1")
    if native:
        env["VAYUN_NATIVE_AGENT"] = "1"
    check_profile(folder, env)
    endpoint = folder / "mcp.json"
    require(not endpoint.exists(), "Expected a fresh profile")
    headroom()
    wall = time_ns()
    start = perf_counter()
    desktop = await asyncio.create_subprocess_exec(
        str(exe), env=env, cwd=folder, creationflags=subprocess.CREATE_NO_WINDOW,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    created = perf_counter()
    roots = {desktop.pid: None}
    client = None
    snapshots = {}
    cold = {"desktop_create": ms(start)}
    try:
        async with asyncio.timeout(55):
            while not endpoint.is_file():
                require(desktop.returncode is None, "Demo exited during startup")
                await asyncio.sleep(.05)
        cold["desktop_endpoint"] = ms(start)
        cold["after_creation"] = ms(created)
        print("Desktop process created and endpoint ready in ms", cold["desktop_create"], cold["desktop_endpoint"], flush=True)
        # Count from completion of process creation, even on a busy host.
        while (remaining := 31 - (perf_counter() - created)) > 0:
            await asyncio.sleep(min(remaining, 4))
            headroom()
            require(desktop.returncode is None, "Demo closed before MCP startup")
        check_profile(folder, env)
        snapshots["desktop"] = await snapshot(roots)
        require(snapshots["desktop"]["native_adapter"] == 1, "Missing isolated desktop")
        birth = (roots[desktop.pid] - 116444736000000000) * 100 - wall
        if 0 <= birth <= cold["desktop_endpoint"] * 1_000_000:
            cold["launch_to_process_birth"] = round(birth / 1_000_000, 4)
        spacing = ms(created)
        start = perf_counter()
        client = await launch(mcp, env, tools="handoff")
        cold["mcp_create"] = ms(start)
        roots[client.proc.pid] = None
        # No form capability or approval handler. Any request aborts the test.
        await client.init({})
        cold["mcp_initialized"] = ms(start)
        require(await client.call("task_status") == {"phase": "idle"}, "Expected an idle Demo desktop")
        cold["mcp_to_idle"] = ms(start)
        print("MCP time to idle in ms", cold["mcp_to_idle"], flush=True)
        snapshots["idle"] = await snapshot(roots)
        seen = set()
        reported = None
        warm = []
        for n in range(1 + WARM):
            headroom()
            check_profile(folder, env)
            require(desktop.returncode is None and client.proc.returncode is None and endpoint.is_file(),
                    "Demo or MCP disconnected")
            start = perf_counter()
            response = await client.request("tools/call", name="run_task",
                                            arguments=dict(text=GOAL, mode="dry", wait=True))
            if response.get("isError"):
                # Classify only known fixed diagnostics. Do not copy text from a task.
                message = response["content"][0]["text"]
                category = {
                    "Vayun is busy with another task": "busy",
                    "Vayun did not answer in time. Check the app before continuing.": "timeout",
                    "Vayun declined this task": "declined",
                }.get(message, "other")
                raise ProbeFailure(f"MCP rejected scripted task {n + 1} after {ms(start)} ms ({category})")
            result = response["structuredContent"]
            require(json.loads(response["content"][0]["text"]) == result, "MCP result mismatch")
            duration = ms(start)
            task = result.get("task")
            count = DEMO_COUNTS.get(result.get("summary"))
            require(isinstance(task, str) and task and task not in seen and result.get("outcome") == "done"
                    and result.get("steps") == STEPS and count and reported in (None, count),
                    "Expected a distinct completed four-step Demo")
            reported = count
            seen.add(task)
            if n:
                warm.append(duration)
            else:
                cold["run_task"] = duration
            current = await snapshot(roots)
            require(not (native or expect_native) or current["python"] == 0, "Unexpected Python child in native Demo")
            snapshots[f"warm_{n}" if n else "first"] = current
        final = await client.call("task_status")
        require(final.get("task") == task and final.get("phase") == "done" and final.get("steps") == STEPS
                and DEMO_COUNTS.get(final.get("summary")) == reported,
                "Final Handoff status did not confirm completion")
        start = perf_counter()
        await client.close()
        close_ms = ms(start)
    finally:
        try:
            if client is not None:
                await client.cleanup()
        finally:
            # The desktop has no remote quit command. Terminate only our disposable
            # process after closing stdio. Never signal an existing installation.
            if desktop.returncode is None:
                desktop.terminate()
            await asyncio.wait_for(desktop.wait(), 8)
            async with asyncio.timeout(12):
                while (await snapshot(roots))["processes"]:
                    await asyncio.sleep(.25)

    last = snapshots[f"warm_{WARM}"]
    return dict(suite="handoff-demo-dry", backend_selection="native" if native else "default",
                launch_gap_ms=spacing, cold_ms=cold, warm_ms=dict(samples=warm, median=median(warm), p95=max(warm)),
                mcp_close_ms=close_ms, completed=len(seen), steps_per_task=len(STEPS),
                summary_step_count=reported, leftover_processes=0,
                peak_python_processes=max(s["python"] for s in snapshots.values()),
                sampled_peak_private_bytes=max(s["private"] for s in snapshots.values()),
                peak_commit_sum_bytes=max(s["peak_commit_sum"] for s in snapshots.values()),
                tree_cpu_ms=dict(total_at_last_sample=last["cpu_ms"],
                                 first=snapshots["first"]["cpu_ms"] - snapshots["idle"]["cpu_ms"],
                                 warm=last["cpu_ms"] - snapshots["first"]["cpu_ms"]),
                snapshots=snapshots)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--exe", "--mcp", "--out"):
        parser.add_argument(flag, type=Path, required=True)
    parser.add_argument("--native-agent", action="store_true", help="Explicitly select the Rust Demo worker")
    parser.add_argument("--expect-native", action="store_true", help="Reject any sampled Python worker, without overriding routing")
    args = parser.parse_args()
    require(sys.platform == "win32" and __debug__, "Requires Windows and Python assertions")
    require("VAYUN_TASK_POLICY" not in os.environ, "Task policy is unsupported by this probe")
    exe, mcp = args.exe.resolve(strict=True), args.mcp.resolve(strict=True)
    require(exe.is_file() and exe.name.lower() == "vayun.exe" and mcp.is_file()
            and mcp.name.lower() in {"vayun.exe", "vayun-mcp.exe"}, "Expected Vayun release binaries")
    require(args.out.suffix.lower() == ".json" and args.out.parent.is_dir() and not args.out.exists(),
            "Choose an unused JSON report path")
    guard()
    with tempfile.TemporaryDirectory(prefix="vayun-demo-") as tmp:
        result = asyncio.run(trial(Path(tmp), exe, mcp, args.native_agent, args.expect_native))
        if args.expect_native:
            require(result["peak_python_processes"] == 0, "Python started during an isolated Demo run")
    with args.out.open("x", encoding="utf-8") as report:
        json.dump(result, report, indent=2)
        report.write("\n")
    print("Verified 9 dry Demo tasks. First and warm median in ms",
          result["cold_ms"]["run_task"], result["warm_ms"]["median"])


if __name__ == "__main__":
    try:
        main()
    except ProbeFailure as failure:
        raise SystemExit(str(failure)) from None
    except Exception as failure:
        # Never persist raw MCP or subprocess output, paths, task IDs or credentials.
        raise SystemExit(f"Demo benchmark aborted ({type(failure).__name__})") from None
