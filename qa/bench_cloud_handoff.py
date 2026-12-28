"""Windows MCP Handoff preflight without credentials, model calls or approvals.

Use reviewed release binaries, one invocation at a time and at least 31 seconds
apart. The expected backend is an assertion, never a routing override. Only
the missing-key path is measured. This does not measure inference or actions.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_remote_demo import ProbeFailure, environment, guard, headroom, launch, ms, require, snapshot
from cloud_close import measure as measure_close


WARM = 4
GOAL = "Offline credential check only. Do not inspect or operate the desktop."
FAILURE = {
    "python": "Set OPENAI_API_KEY to use the openai provider. (nothing changed)",
    "rust": "The selected cloud model needs an API key.",
}
SETTINGS = dict(model=dict(provider="openai", model="offline-check"), mode="act", mcpEnabled=True,
                setupSeen=True, mcpApprovals=False, showMascot=False, checkUpdates=False, keepHistory=False,
                confirmRisky=True, confirmAll=True, pauseOnInput=True, backgroundInput=False, earlyStart=False,
                localDecisionModel=False, decisionVision=False, micOn=False, voiceOn=False,
                shortcuts={"toggle": "Ctrl+Alt+Shift+F10"})


def profile(default_cloud):
    if default_cloud:
        return dict(SETTINGS, model=dict(provider="openai", model="gpt-5.4-mini"))
    return SETTINGS


def isolated(folder, bridge, *, default_cloud=False):
    # Start from the allowlist, never the caller's credentials. Nonempty ASCII
    # whitespace shadows the vault in login_env::lookup. Both planners reject
    # the trimmed empty value before any request or driver connection.
    env = environment(folder)
    # Keep Windows' system folders available for WebView2. The probe helper
    # already isolates Vayun, the MCP rendezvous and the browser profile.
    env.update(TEMP=str(folder), TMP=str(folder))
    env.update(VAYUN_BRIDGE_DIR=str(bridge), OPENAI_API_KEY=" ",
               OTEL_SDK_DISABLED="true", HF_HUB_OFFLINE="1", PYTHONDONTWRITEBYTECODE="1")
    if not default_cloud:
        env["VAYUN_NATIVE_CLOUD_HANDOFF"] = "1"
    (folder / "settings.json").write_text(json.dumps(profile(default_cloud)), encoding="utf-8")
    return env


def check_profile(folder, env, *, default_cloud=False):
    saved = json.loads((folder / "settings.json").read_text(encoding="utf-8"))
    routing = ("VAYUN_NATIVE_CLOUD_HANDOFF" not in env if default_cloud
               else env.get("VAYUN_NATIVE_CLOUD_HANDOFF") == "1")
    require(all(saved.get(k) == v for k, v in profile(default_cloud).items())
            and env.get("OPENAI_API_KEY") == " " and routing
            and env["VAYUN_HOME"] == str(folder) and env["VAYUN_MCP_FILE"] == str(folder / "mcp.json")
            and env["WEBVIEW2_USER_DATA_FOLDER"] == str(folder / "webview")
            and not {"VAYUN_FAKE", "VAYUN_TASK_POLICY", "VAYUN_NATIVE_AGENT", "VAYUN_NATIVE_HANDOFF"} & env.keys(),
            "Expected an isolated, keyless OpenAI profile")


async def rejected(client, expect, seen):
    start = perf_counter()
    # Waiting for the worker's terminal event includes Python initialization.
    # This only bounds the benchmark reader. MCP's admission deadline is unchanged.
    previous = client.read_timeout
    client.read_timeout = 90
    try:
        response = await client.request("tools/call", name="run_task",
                                        arguments=dict(text=GOAL, mode="act", wait=True))
    finally:
        client.read_timeout = previous
    elapsed = ms(start)
    if response.get("isError"):
        category = {
            "Vayun is busy with another task": "busy",
            "Vayun did not answer in time. Check the app before continuing.": "timeout",
            "Vayun declined this task": "declined",
        }.get(response["content"][0]["text"], "other")
        raise ProbeFailure(f"MCP rejected task {len(seen) + 1} before the key check ({category})")
    result = response["structuredContent"]
    require(json.loads(response["content"][0]["text"]) == result, "MCP result mismatch")
    task = result.get("task")
    require(isinstance(task, str) and task and task not in seen, "Missing or repeated task ID")
    require(result.get("outcome") == "failed" and result.get("steps") == [], "Expected failure before any action")
    require(result.get("failure") == FAILURE[expect], "Unexpected failure category or backend")
    seen.add(task)
    return task, elapsed


async def trial(folder, exe, mcp, expect, *, default_cloud=False):
    env = isolated(folder, exe.parent / "bridge", default_cloud=default_cloud)
    endpoint = folder / "mcp.json"
    require(not endpoint.exists(), "Expected a fresh profile")
    check_profile(folder, env, default_cloud=default_cloud)
    headroom()
    start = perf_counter()
    desktop = await asyncio.create_subprocess_exec(
        str(exe), env=env, cwd=folder, creationflags=subprocess.CREATE_NO_WINDOW,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    created = perf_counter()
    roots = {desktop.pid: None}
    cold = {"desktop_create": ms(start)}
    client = None
    snapshots = {}
    try:
        async with asyncio.timeout(55):
            while not endpoint.is_file():
                require(desktop.returncode is None, "Desktop closed during startup")
                await asyncio.sleep(.05)
        cold["desktop_endpoint"] = ms(start)
        cold["after_creation"] = ms(created)
        print("Desktop ready in ms", cold["desktop_endpoint"], flush=True)
        while (remaining := 31 - (perf_counter() - created)) > 0:
            await asyncio.sleep(min(remaining, 4))
            headroom()
            require(desktop.returncode is None, "Desktop closed before MCP startup")
        check_profile(folder, env, default_cloud=default_cloud)
        snapshots["desktop"] = await snapshot(roots)
        require(snapshots["desktop"]["native_adapter"] == 1 and snapshots["desktop"]["python"] == 0,
                "Expected one desktop without a preloaded worker")
        spacing = ms(created)
        start = perf_counter()
        client = await launch(mcp, env, tools="handoff")
        cold["mcp_create"] = ms(start)
        roots[client.proc.pid] = None
        # No form capability, answers or automatic retries.
        await client.init({})
        cold["mcp_initialized"] = ms(start)
        require(await client.call("task_status") == {"phase": "idle"}, "Expected idle Handoff")
        cold["mcp_to_idle"] = ms(start)
        print("MCP ready in ms", cold["mcp_to_idle"], flush=True)
        snapshots["idle"] = await snapshot(roots)
        require(snapshots["idle"]["python"] == 0, "Python launched before the first task")
        warm, seen = [], set()
        for n in range(1 + WARM):
            headroom()
            check_profile(folder, env, default_cloud=default_cloud)
            require(desktop.returncode is None and client.proc.returncode is None and endpoint.is_file(),
                    "Desktop or MCP disconnected")
            task, duration = await rejected(client, expect, seen)
            print("Missing key confirmed, task", n + 1, "ms", duration, flush=True)
            if n:
                warm.append(duration)
            else:
                cold["run_task"] = duration
            current = await snapshot(roots)
            require(current["python"] == int(expect == "python"), "Unexpected bridge worker count")
            snapshots[f"warm_{n}" if n else "first"] = current
        final = await client.call("task_status")
        require(final == dict(task=task, phase="failed", steps=[], failure=FAILURE[expect]),
                "Final Handoff status did not confirm the missing credential")
        close_ms, close_parts = await measure_close(client.proc, roots[client.proc.pid])
    finally:
        try:
            if client is not None:
                await client.cleanup()
        finally:
            if desktop.returncode is None:
                desktop.terminate()
            await asyncio.wait_for(desktop.wait(), 8)
            async with asyncio.timeout(12):
                while (await snapshot(roots))["processes"]:
                    await asyncio.sleep(.25)

    last = snapshots[f"warm_{WARM}"]
    return dict(suite="handoff-cloud-missing-key", backend_selection=expect, launch_gap_ms=spacing,
                default_cloud=default_cloud, model=profile(default_cloud)["model"], mcp_close_parts_ms=close_parts,
                cold_ms=cold, warm_ms=dict(samples=warm, median=median(warm), p95=max(warm)),
                mcp_close_ms=close_ms, rejected_missing_key=len(seen), steps_per_task=0, leftover_processes=0,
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
    parser.add_argument("--expect", choices=tuple(FAILURE), required=True)
    parser.add_argument("--default-cloud", action="store_true",
                        help="Test OpenAI gpt-5.4-mini with a blank key and no Cloud Handoff routing override")
    args = parser.parse_args()
    require(sys.platform == "win32" and __debug__, "Requires Windows and Python assertions")
    require("VAYUN_TASK_POLICY" not in os.environ, "Task policy is unsupported by this probe")
    exe, mcp = args.exe.resolve(strict=True), args.mcp.resolve(strict=True)
    bridge = exe.parent / "bridge"
    require(exe.is_file() and exe.name.lower() == "vayun.exe" and mcp.is_file()
            and mcp.name.lower() in {"vayun.exe", "vayun-mcp.exe"}, "Expected reviewed release binaries")
    # Only the reference has a Python runtime. The native package has none to compare with.
    require((args.expect == "rust" or (bridge / "runtime/python.exe").is_file()) and not (bridge / ".venv").exists(),
            "Expected a packaged runtime for the controlled comparison")
    require(args.out.suffix.lower() == ".json" and args.out.parent.is_dir() and not args.out.exists(),
            "Choose an unused JSON report path")
    guard()
    with tempfile.TemporaryDirectory(prefix="vayun-keyless-") as tmp:
        result = asyncio.run(trial(Path(tmp), exe, mcp, args.expect, default_cloud=args.default_cloud))
    with args.out.open("x", encoding="utf-8") as report:
        json.dump(result, report, indent=2)
        report.write("\n")
    print("Verified five missing-key rejections. First and warm median in ms",
          result["cold_ms"]["run_task"], result["warm_ms"]["median"])


if __name__ == "__main__":
    try:
        main()
    except ProbeFailure as failure:
        raise SystemExit(str(failure)) from None
    except Exception as failure:
        raise SystemExit(f"Cloud preflight aborted ({type(failure).__name__})") from None
