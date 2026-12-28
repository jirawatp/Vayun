"""Measure Windows --mcp --tools handoff release binaries against a disposable fake app."""

import argparse
import asyncio
from contextlib import AsyncExitStack, ExitStack
import ctypes as ct
from ctypes import wintypes as win
from functools import cache
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bridge"))
from tests.fake_app import FakeApp, until

CONTRACT = ROOT / "protocol/mcp-handoff.json"
BUILD = ROOT / "build"


class Entry(ct.Structure):
    _fields_ = [("size", win.DWORD), ("unused", win.DWORD), ("pid", win.DWORD),
                ("heap", ct.c_size_t), ("module", win.DWORD), ("threads", win.DWORD),
                ("parent", win.DWORD), ("priority", win.LONG), ("flags", win.DWORD),
                ("name", win.WCHAR * 260)]


class Memory(ct.Structure):
    _fields_ = [("size", win.DWORD), ("faults", win.DWORD), ("peak_ws", ct.c_size_t),
                ("ws", ct.c_size_t), ("quota", ct.c_size_t * 4), ("commit", ct.c_size_t),
                ("peak_commit", ct.c_size_t), ("private", ct.c_size_t)]


def _family(roots, processes, created):
    """A child may outlive a parent whose numeric PID Windows has reused."""
    children = {}
    for pid, (parent, _) in processes.items():
        children.setdefault(parent, []).append(pid)
    prior = roots if isinstance(roots, dict) else {}
    known = set(roots)
    pending = list(known)
    while pending:
        parent = pending.pop()
        born = prior.get(parent)
        if parent in processes:
            live = created(parent)
            if born is not None and born != live:
                raise ValueError("Tracked process ID changed owner during the trial")
            born = live
        for pid in children.get(parent, ()):
            if pid in known:
                continue
            # Keep orphan checks from dead roots and ties at FILETIME resolution.
            if born is not None and created(pid) < born:
                continue
            known.add(pid)
            pending.append(pid)
    return known.intersection(processes)


def _roles(pids, processes, kinds):
    """Count each kind. The native build is its own driver: a vayun.exe that a vayun.exe started."""
    app = "native_adapter"
    counts = dict.fromkeys(("driver", "capture_helper", "session_helper", app), 0)
    for pid in pids:
        parent = processes[pid][0]
        kind = "driver" if kinds[pid] == app and parent in pids and kinds[parent] == app else kinds[pid]
        if kind in counts:
            counts[kind] += 1
    return counts


def sample(roots, *, driver_counts=False):
    """Aggregate just these launchers and descendants. Do not retain process names."""
    api = ct.WinDLL("kernel32", use_last_error=True)
    api.CreateToolhelp32Snapshot.restype = api.OpenProcess.restype = win.HANDLE
    snapshot = win.HANDLE(api.CreateToolhelp32Snapshot(2, 0))
    entry = Entry(size=ct.sizeof(Entry))
    processes = {}
    kinds = {}
    labels = {"python.exe": "python", "conhost.exe": "console"}
    if driver_counts:
        labels.update({"computer-use-driver.exe": "driver", "computer-use-capture.exe": "capture_helper",
                       "computer-use-child-session.exe": "session_helper", "vayun.exe": "native_adapter"})
    try:
        if not api.Process32FirstW(snapshot, ct.byref(entry)):
            raise ct.WinError(ct.get_last_error())
        while True:
            processes[entry.pid] = (entry.parent, entry.threads)
            kinds[entry.pid] = labels.get(entry.name.lower())
            if not api.Process32NextW(snapshot, ct.byref(entry)):
                if ct.get_last_error() != 18:
                    raise ct.WinError(ct.get_last_error())
                break
    finally:
        api.CloseHandle(snapshot)
    with ExitStack() as handles:
        @cache
        def opened(pid):
            # Use the same handle for the parentage check and all resource counters.
            handle = win.HANDLE(api.OpenProcess(0x410, False, pid))
            if not handle:
                raise ct.WinError(ct.get_last_error())
            handles.callback(api.CloseHandle, handle)
            times = (ct.c_uint64 * 4)()
            if not api.GetProcessTimes(handle, *(ct.byref(times, i * 8) for i in range(4))):
                raise ct.WinError(ct.get_last_error())
            return handle, times

        pids = _family(roots, processes, lambda pid: opened(pid)[1][0])
        # Keep birth times only in memory to recognize an older unrelated
        # child even after a launcher has exited.
        identities = {pid: opened(pid)[1][0] for pid in pids}
        totals = dict(processes=len(pids), threads=0, handles=0, cpu_ms=0, private=0, ws=0,
                      peak_ws_sum=0, peak_commit_sum=0, read_bytes=0, write_bytes=0)
        for pid in pids:
            handle, times = opened(pid)
            m, count = Memory(size=ct.sizeof(Memory)), win.DWORD()
            io = (ct.c_uint64 * 6)()
            if not (api.K32GetProcessMemoryInfo(handle, ct.byref(m), m.size)
                    and api.GetProcessHandleCount(handle, ct.byref(count))
                    and api.GetProcessIoCounters(handle, ct.byref(io))):
                raise ct.WinError(ct.get_last_error())
            totals["threads"] += processes[pid][1]
            totals["handles"] += count.value
            totals["private"] += m.private
            totals["ws"] += m.ws
            totals["peak_ws_sum"] += m.peak_ws
            totals["peak_commit_sum"] += m.peak_commit
            totals["cpu_ms"] += (times[2] + times[3]) / 10000
            totals["read_bytes"] += io[3]
            totals["write_bytes"] += io[4]
    if driver_counts:
        totals.update(_roles(pids, processes, kinds))
    totals["python"] = sum(kinds[pid] == "python" for pid in pids)
    totals["console"] = sum(kinds[pid] == "console" for pid in pids)
    return totals, identities


def isolated(home, app, native):
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "COMSPEC", "PATH") if k in os.environ}
    env.update(dict.fromkeys(("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA",
                              "VAYUN_HOME"), str(home)))
    endpoint = home / "mcp.json"
    endpoint.write_text(json.dumps(dict(port=app.port, token=app.token)), encoding="utf8")
    # No runtime or Python import path available to a candidate.
    bridge = home / "absent" if native else ROOT / "src-tauri/target/release/bridge"
    return dict(env, VAYUN_MCP_FILE=str(endpoint), VAYUN_BRIDGE_DIR=str(bridge),
                OTEL_SDK_DISABLED="true", PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1")


class Client:
    def __init__(self, proc):
        self.proc = proc
        self.sequence = 0
        self.read_timeout = 10

    async def send(self, **fields):
        wire = json.dumps(dict(jsonrpc="2.0", **fields), separators=(",", ":")).encode() + b"\n"
        self.proc.stdin.write(wire)
        await self.proc.stdin.drain()

    async def read(self):
        line = await asyncio.wait_for(self.proc.stdout.readline(), self.read_timeout)
        if not line:
            raise RuntimeError("MCP connection closed")
        return json.loads(line)

    async def request(self, method, **params):
        self.sequence += 1
        await self.send(id=self.sequence, method=method, params=params)
        response = await self.read()
        assert response["id"] == self.sequence and "error" not in response
        return response["result"]

    async def call(self, name, **arguments):
        result = await self.request("tools/call", name=name, arguments=arguments)
        assert not result.get("isError"), name
        assert json.loads(result["content"][0]["text"]) == result["structuredContent"]
        return result["structuredContent"]

    async def init(self, capabilities, version="2025-11-25", *,
                   expected=("run_task", "set_mode", "task_status", "stop")):
        info = await self.request("initialize", protocolVersion=version, capabilities=capabilities,
                                  clientInfo=dict(name="offline", version="1"))
        assert info["protocolVersion"] == version and info["serverInfo"]["name"] == "vayun"
        await self.send(method="notifications/initialized")
        tools = (await self.request("tools/list"))["tools"]
        assert tuple(tool["name"] for tool in tools) == expected
        return dict(instructions=info["instructions"], tools=tools)

    async def close(self, *, legacy_late_reply=False):
        self.proc.stdin.close()
        assert await asyncio.wait_for(self.proc.wait(), 10) == 0
        diagnostics = await self.proc.stderr.read()
        if diagnostics:
            # Only the pinned Python SDK reports an expired request ID to stderr.
            assert legacy_late_reply and b"Received response with an unknown" in diagnostics

    async def cleanup(self):
        if self.proc.returncode is None:
            self.proc.kill()
            await self.proc.wait()


async def launch(exe, env, *, tools="handoff"):
    proc = await asyncio.create_subprocess_exec(
        str(exe), "--mcp", "--tools", tools, stdin=-1, stdout=-1, stderr=-1,
        cwd=env["VAYUN_HOME"], env=env, creationflags=subprocess.CREATE_NO_WINDOW)
    return Client(proc)


async def timed(values, method, *args, **kwargs):
    started = perf_counter()
    result = await method(*args, **kwargs)
    values.append(round((perf_counter() - started) * 1000, 4))
    return result


async def trial(exe, native, freeze=False, *, pacer=None):
    row = dict(start_ms=[], first_ms=[], status_ms=[], start_task_ms=[], stop_ms=[], close_ms=[], idle={})
    clients, all_pids = [], {}
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        async with FakeApp() as app, AsyncExitStack() as cleanup:
            env = isolated(Path(tmp), app, native)
            for n in range(1, 5):
                if pacer is not None:
                    await pacer.wait()
                start = perf_counter()
                client = await launch(exe, env)
                cleanup.push_async_callback(client.cleanup)
                clients.append(client)
                contract = await client.init({})
                row["start_ms"].append(round((perf_counter() - start) * 1000, 4))
                if pacer is not None:
                    pacer.started()
                if freeze and n == 1:
                    with CONTRACT.open("x", encoding="utf8") as f:
                        json.dump(contract, f, indent=2, ensure_ascii=False)
                        f.write("\n")
                assert contract == json.loads(CONTRACT.read_text(encoding="utf8"))
                assert app.clients == n - 1
                assert await timed(row["first_ms"], client.call, "task_status") == {"phase": "idle"}
                await until(lambda: app.clients == n)
                if n in (1, 2, 4):
                    await asyncio.sleep(.25)
                    data, pids = sample(c.proc.pid for c in clients)
                    assert data["python"] == (0 if native else n), data
                    assert len(pids) == n + data["python"] + data["console"], data
                    all_pids.update(pids)
                    row["idle"][n] = data
            for _ in range(30):
                assert await timed(row["status_ms"], client.call, "task_status") == {"phase": "idle"}
            for cycle in range(8):
                result = await timed(row["start_task_ms"], client.call, "run_task",
                                     text="ทดสอบ", mode="dry", wait=False)
                assert result == dict(task=app.task, phase="working", steps=[])
                if cycle == 7:
                    assert app.busy
                    row["active"], pids = sample(c.proc.pid for c in clients)
                    all_pids.update(pids)
                stopped = await timed(row["stop_ms"], client.call, "stop")
                assert stopped == dict(task=app.task, phase="stopped", steps=[])
            row["after_stop"], pids = sample(c.proc.pid for c in clients)
            all_pids.update(pids)
            assert [r["type"] for r in app.received] == ["run_task", "stop"] * 8
            row["commands"] = len(app.received)
            # Close a client mid-call. A disconnect must never cause an automatic replay.
            await client.send(id="pending", method="tools/call",
                              params=dict(name="run_task", arguments=dict(text="pending", mode="dry")))
            await until(lambda: app.busy)
            row["pending"], pids = sample(c.proc.pid for c in clients)
            all_pids.update(pids)
            while clients:
                await timed(row["close_ms"], clients.pop().close)
                await until(lambda: app.clients == len(clients))
            await asyncio.sleep(.25)
            row["leftover"], _ = sample(all_pids)
            assert not row["leftover"]["processes"] and len(app.received) == 17
    return row


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--freeze", action="store_true", help="Create the original tool contract once")
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    assert __debug__ and 1 <= args.rounds <= 10 and not (args.freeze and args.native)
    exe = args.exe.resolve(strict=True)
    data = dict(sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), size=exe.stat().st_size, rows=[])
    label = "rust" if args.native else "python"
    for i in range(args.rounds):
        row = await asyncio.wait_for(trial(exe, args.native, args.freeze and i == 0), 100)
        data["rows"].append(row)
        print(label, i + 1, "start ms", median(row["start_ms"]), "4 private MiB",
              round(row["idle"][4]["private"] / 2**20, 2), "remaining", row["leftover"]["processes"], flush=True)
    (BUILD / f"mcp-handoff-{label}.json").write_text(json.dumps(data, indent=2), encoding="utf8")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(main())
