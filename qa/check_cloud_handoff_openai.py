"""One operator-authorized Windows MCP Cloud Handoff check, with no desktop steps.

Only run --live-openai with prior authorization for one potentially billable
OpenAI text request using the specified task model. Keep 31 seconds between
independent launches. Never retry an uncertain delivery. The probe accepts
only the first matching planning prompt and declines every other request.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_cloud_handoff import SETTINGS, ProbeFailure, guard, headroom, isolated, launch, ms, require, snapshot


GOAL = ('This is a text-only connectivity check. Desktop access is forbidden. No reads, screenshots, '
        'clicks, keys or actions. Reply immediately with only {"done":"VAYUN_CLOUD_OK"}.')
SUMMARY = "VAYUN_CLOUD_OK"


def planning_prompt(model):
    message = ("Vayun needs your permission for this step.\n\n"
               f"Allow openai/{model} to plan this task? Up to 16 paid requests may send the task, "
               "the last four actions (including typed text) and short app captions. No screenshots or OCR. "
               "Each desktop action needs separate approval.")
    schema = dict(type="object", properties=dict(allow=dict(type="boolean", title="Allow this step")),
                  required=["allow"])
    return dict(mode="form", message=message, requestedSchema=schema)


def settings(model):
    return dict(SETTINGS, model=dict(provider="openai", model=model), mcpApprovals=True)


def check_profile(folder, env, model):
    saved = json.loads((folder / "settings.json").read_text(encoding="utf-8"))
    require(all(saved.get(k) == v for k, v in settings(model).items())
            and env["VAYUN_HOME"] == str(folder) and env["VAYUN_MCP_FILE"] == str(folder / "mcp.json")
            and env["WEBVIEW2_USER_DATA_FOLDER"] == str(folder / "webview")
            and env["VAYUN_NATIVE_CLOUD_HANDOFF"] == "1" and env["VAYUN_BRIDGE_DIR"] == str(folder / "empty")
            and not any((folder / "empty").iterdir())
            and not {"OPENAI_API_KEY", "VAYUN_FAKE", "VAYUN_NATIVE_HANDOFF", "VAYUN_NATIVE_AGENT",
                     "VAYUN_TASK_POLICY"} & env.keys()
            and not any(k.startswith("VAYUN_DM_") for k in env),
            "Expected the isolated native-only OpenAI test profile")


async def native_only(roots):
    headroom()
    # The shared sampler also rejects drivers and capture/session helpers.
    require((await snapshot(roots))["python"] == 0, "Unexpected Python worker")


async def one_task(client, folder, env, model, roots, report):
    client.read_timeout = 65
    client.sequence += 1
    call_id = client.sequence
    start = perf_counter()
    await client.send(id=call_id, method="tools/call",
                      params=dict(name="run_task", arguments=dict(text=GOAL, mode="act", wait=True)))
    while True:
        event = await client.read()
        if event.get("method") != "elicitation/create":
            break
        request = event.get("id")
        matches = (not report["consent_sent"] and isinstance(request, str)
                   and re.fullmatch("[a-f0-9]{32}", request)
                   and event == dict(jsonrpc="2.0", id=request, method="elicitation/create",
                                     params=planning_prompt(model)))
        if not matches:
            await client.send(id=request, result=dict(action="decline"))
            raise ProbeFailure("Declined an unexpected or repeated prompt")
        check_profile(folder, env, model)
        await native_only(roots)
        report["consent_sent"] = True
        approved = perf_counter()
        report["to_consent_ms"] = ms(start)
        await client.send(id=request, result=dict(action="accept", content=dict(allow=True)))
    report["task_ms"] = ms(start)
    if report["consent_sent"]:
        report["after_consent_ms"] = ms(approved)
    require(event.get("id") == call_id and event.get("jsonrpc") == "2.0"
            and "error" not in event and "method" not in event, "Unexpected MCP response")
    result = event["result"]
    require(not result.get("isError"), "Task rejected by MCP")
    outcome = result["structuredContent"]
    require(json.loads(result["content"][0]["text"]) == outcome, "Inconsistent MCP result")
    if outcome.get("outcome") == "failed":
        category = {
            "The selected cloud model needs an API key.": "missing task credential",
            "The model could not answer. Check the selected provider and model.": "provider unavailable",
            "The cloud provider rejected the request format for this model.": "request format",
            "The cloud provider rejected the task key.": "credential rejected",
            "The cloud provider denied access (HTTP 403).": "access denied (403)",
            "The cloud model or endpoint was not found (HTTP 404).": "not found (404)",
            "The cloud provider reported a rate or quota limit.": "rate or quota limit",
            "The cloud provider reported a server error.": "server error",
            "The cloud request timed out.": "timeout",
            "Could not connect securely to the cloud provider.": "connection failure",
            "The model did not return one supported action or a final answer.": "unsupported reply",
        }.get(outcome.get("failure"), "task failed")
        report["category"] = category
        raise ProbeFailure(category)
    task = outcome.get("task")
    require(report["consent_sent"] and isinstance(task, str) and task
            and outcome == dict(task=task, outcome="done", steps=[], summary=SUMMARY),
            "Expected the exact text-only completion after consent")
    require(await client.call("task_status") == dict(task=task, phase="done", steps=[], summary=SUMMARY),
            "Final task status mismatch")
    await native_only(roots)


async def trial(folder, exe, mcp, model, report):
    # No runtime or helper exists here, even if an old app tries to fall back.
    bridge = folder / "empty"
    bridge.mkdir()
    env = isolated(folder, bridge)
    del env["OPENAI_API_KEY"]  # Remove the preflight placeholder, including from the MCP client.
    (folder / "settings.json").write_text(json.dumps(settings(model)), encoding="utf-8")
    endpoint = folder / "mcp.json"
    check_profile(folder, env, model)
    require(not endpoint.exists(), "Expected a fresh profile")
    headroom()
    # Pass through the existing task variable only to Vayun. With no variable,
    # the app consults its own task keychain. This probe never opens a key store.
    desktop_env = env.copy()
    if "OPENAI_API_KEY" in os.environ:
        desktop_env["OPENAI_API_KEY"] = os.environ["OPENAI_API_KEY"]
    start = perf_counter()
    desktop = await asyncio.create_subprocess_exec(
        str(exe), env=desktop_env, cwd=folder, creationflags=subprocess.CREATE_NO_WINDOW,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    del desktop_env
    created = perf_counter()
    roots = {desktop.pid: None}
    client = None
    try:
        async with asyncio.timeout(55):
            while not endpoint.is_file():
                require(desktop.returncode is None, "Desktop exited during startup")
                await asyncio.sleep(.05)
        report["desktop_ms"] = ms(start)
        while (remaining := 31 - (perf_counter() - created)) > 0:
            await asyncio.sleep(min(remaining, 4))
            require(desktop.returncode is None, "Desktop exited before MCP startup")
            headroom()
        check_profile(folder, env, model)
        await native_only(roots)
        report["launch_gap_ms"] = ms(created)
        client = await launch(mcp, env, tools="handoff")
        roots[client.proc.pid] = None
        await client.init({"elicitation": {"form": {}}})
        require(await client.call("task_status") == {"phase": "idle"}, "Expected an idle desktop")
        await native_only(roots)
        check_profile(folder, env, model)
        require(desktop.returncode is None and endpoint.is_file(), "Isolated desktop disconnected")
        await one_task(client, folder, env, model, roots, report)
        await client.close()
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


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--live-openai", action="store_true", required=True,
                        help="Confirm prior permission for the one paid text check")
    parser.add_argument("--model", required=True)
    for flag in ("--exe", "--mcp", "--out"):
        parser.add_argument(flag, type=Path, required=True)
    args = parser.parse_args()
    require(sys.platform == "win32" and __debug__, "Requires Windows and Python assertions")
    require("VAYUN_TASK_POLICY" not in os.environ, "A task policy is unsupported by this test")
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.:+@-]{0,127}", args.model)
            and not args.model.lower().startswith("sk-"), "Invalid model identifier")
    exe, mcp = args.exe.resolve(strict=True), args.mcp.resolve(strict=True)
    require(exe.is_file() and exe.name.lower() == "vayun.exe" and mcp.is_file()
            and mcp.name.lower() in {"vayun.exe", "vayun-mcp.exe"}, "Expected reviewed release binaries")
    require(args.out.suffix.lower() == ".json" and args.out.parent.is_dir() and not args.out.exists(),
            "Choose an unused JSON report path")
    guard()
    report = dict(suite="handoff-openai-text", consent_sent=False, verified=False)
    with args.out.open("x", encoding="utf-8") as output:
        try:
            with tempfile.TemporaryDirectory(prefix="vayun-text-") as tmp:
                asyncio.run(trial(Path(tmp), exe, mcp, args.model, report))
            report.update(verified=True, steps=0, leftover_processes=0)
        finally:
            json.dump(report, output, indent=2)
            output.write("\n")
    print("Verified one OpenAI text-only Handoff and no desktop steps")


if __name__ == "__main__":
    try:
        main()
    except ProbeFailure as failure:
        raise SystemExit(str(failure)) from None
    except Exception as failure:
        raise SystemExit(f"Cloud check aborted ({type(failure).__name__})") from None
