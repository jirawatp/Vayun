"""Compare Windows bridge preparation with and without MCP startup deferral.

Run with `python qa/bench_mcp_idle.py` after staging the Windows runtime. Measures
imports and agent construction in fresh children. No model request, driver or GUI.
"""

import asyncio
import ctypes
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def deny_external(event, args):
    if event in {"socket.connect", "socket.getaddrinfo", "subprocess.Popen", "os.system"}:
        raise RuntimeError("Network and process launch are disabled during the measurement")


def private_mib():
    # PROCESS_MEMORY_COUNTERS_EX on x64 has two DWORDs followed by nine SIZE_Ts.
    counters = (ctypes.c_size_t * 10)()
    size = ctypes.sizeof(counters)
    if size != 80:
        raise RuntimeError("Use the Windows x64 runtime")
    if not ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.c_void_p(-1), ctypes.byref(counters), size):
        raise ctypes.WinError()
    return counters[9] / (1024 * 1024)


async def measure():
    # Install the hook after asyncio has initialized its own wakeup socket.
    sys.addaudithook(deny_external)
    sys.path.insert(0, str(ROOT / "bridge"))
    start = time.perf_counter()
    from openskydive_bridge import __main__ as bridge

    args = bridge._arguments([])
    agent, desktop = bridge._agent(args, None), bridge._desktop(args)
    agent._connect_driver = lambda: None
    try:
        bridge._warm(agent, os.environ, desktop)
        deferred = os.environ["VAYUN_DEFER_AGENT"] == "1"
        pending = desktop._loading if deferred else agent._building
        assert pending is not None
        await asyncio.shield(pending)
        assert (agent._agent is None) == deferred and desktop._connection is None
        print(json.dumps([(time.perf_counter() - start) * 1000, private_mib()]), flush=True)
    finally:
        await desktop.close()
        await agent.close()


def compare():
    runtime = ROOT / "build/runtime/python.exe"
    keep = "SystemRoot WINDIR ComSpec SystemDrive TEMP TMP USERPROFILE LOCALAPPDATA APPDATA ProgramData PATH"
    env = {key: os.environ[key] for key in keep.split() if key in os.environ}
    env.update(OTEL_SDK_DISABLED="true", HF_HUB_OFFLINE="1", DO_NOT_TRACK="1",
               VAYUN_RUN_LOGS="off", VAYUN_LOCATE="off", VAYUN_PROVIDER="ollama", VAYUN_MODEL="local-fixture")
    samples = {"builtin": [], "drive": []}
    for mode in ("builtin", "drive", "drive", "builtin", "builtin", "drive"):
        child = subprocess.run(
            [str(runtime), "-I", "-B", str(Path(__file__).resolve()), "--child"],
            env=dict(env, VAYUN_DEFER_AGENT="1" if mode == "drive" else "0"),
            cwd=ROOT / "bridge", capture_output=True, timeout=90, check=True,
        )
        ms, mib = json.loads(child.stdout.splitlines()[-1])
        samples[mode].append((ms, mib))
        print(f"{mode}: {ms:.0f} ms, {mib:.2f} MiB", flush=True)
    for mode, values in samples.items():
        ms, mib = map(median, zip(*values))
        print(f"{mode} median: {ms:.0f} ms, {mib:.2f} MiB")


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("Windows x64 only")
    if sys.argv[1:] == ["--child"]:
        asyncio.run(measure())
    else:
        compare()
