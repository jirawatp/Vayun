"""Manual Windows MCP acceptance test. Only for an operator-authorized test run.

The closed plan uses the visible Rust fixture only. Never use this test
against an installed or third-party MCP server. The MCP client's answer comes
from the operator. No general-purpose action or automatic allow option.
"""

import asyncio
import base64
import ctypes as ct
from ctypes import wintypes
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from uuid import uuid4

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "src-tauri/target/release/vayun.exe"
TARGET = ROOT / "build/fixture-target/debug/vayun-fixture.exe"
TIMEOUT = 50
USER = ct.WinDLL("user32", use_last_error=True)
USER.GetForegroundWindow.restype = wintypes.HWND
USER.GetWindowThreadProcessId.argtypes = (wintypes.HWND, ct.POINTER(wintypes.DWORD))
USER.GetWindowTextW.argtypes = (wintypes.HWND, wintypes.LPWSTR, ct.c_int)
READ = "Capture foreground window and share the window image with the MCP client?"
ASK = "Allow this one action on the observed window? "
NO_TEXT = " · no recognized text is known at this point"
HEADER = "Vayun needs your permission for this step.\n\n"
EXPECTED = "Vayun42"
RELEASE = EXE.parent


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def elapsed(t):
    return round((time.perf_counter() - t) * 1000, 3)


def status(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def foreground(path, pid):
    result = status(path)
    handle = USER.GetForegroundWindow()
    owner = wintypes.DWORD()
    USER.GetWindowThreadProcessId(handle, ct.byref(owner))
    title = ct.create_unicode_buffer(64)
    USER.GetWindowTextW(handle, title, len(title))
    require(handle == result["hwnd"] and owner.value == result["pid"] == pid
            and title.value == result["title"] and re.fullmatch(r"Vayun input check [0-9a-f]{12}", title.value)
            and result["app"].lower() == "vayun-fixture" and result["foreground"]
            and not result["closed"] and result["focusLosses"] == 0, "Target lost focus or identity")
    return result


def overlapping(target, app_pid):
    # Record only whether the QA window is obscured. No titles or app names.
    USER.GetWindow.argtypes = (wintypes.HWND, wintypes.UINT)
    USER.GetWindow.restype = wintypes.HWND
    win = target["hwnd"]
    box = target["window"]
    x, y = box["x"], box["y"]
    out = []
    for _ in range(256):
        win = USER.GetWindow(win, 3)
        if not win:
            return out
        hwnd = wintypes.HWND(win)
        if not USER.IsWindowVisible(hwnd) or USER.IsIconic(hwnd):
            continue
        rect = wintypes.RECT()
        cloaked = wintypes.DWORD()
        if not USER.GetWindowRect(hwnd, ct.byref(rect)):
            continue
        if not (rect.left < x+box["width"] and rect.top < y+box["height"] and rect.right > x and rect.bottom > y):
            continue
        ct.windll.dwmapi.DwmGetWindowAttribute(hwnd, 14, ct.byref(cloaked), 4)
        if cloaked.value:
            continue
        owner = wintypes.DWORD()
        USER.GetWindowThreadProcessId(hwnd, ct.byref(owner))
        out.append(("own" if owner.value == app_pid else "other",
                    rect.left<=x and rect.top<=y and rect.right>=x+box["width"] and rect.bottom>=y+box["height"],
                    bool(USER.GetWindowLongW(hwnd,-20) & 32)))
    raise RuntimeError("Window order uncertain")


def cursor():
    p = wintypes.POINT()
    require(USER.GetPhysicalCursorPos(ct.byref(p)), "No cursor position")
    return p.x, p.y


def verify_image(result, target):
    # Only decode the named fixture's window image, never write image bytes.
    images = [v for v in result["content"] if v["type"] == "image"]
    require(len(images) == 1 and images[0]["mimeType"] == "image/png", "Missing native PNG")
    label = next((b["text"] for b in result["content"] if b["type"] == "text"
                  and b["text"].startswith("Foreground app ")), "")
    match = re.search(r"Desktop rectangle \((-?\d+), (-?\d+)\), (\d+) x (\d+)\.", label)
    require(match and label.lower().startswith("foreground app vayun-fixture."), "Wrong app or missing geometry")
    left, top, width, height = map(int, match.groups())
    with Image.open(io.BytesIO(base64.b64decode(images[0]["data"], validate=True))) as image:
        require(image.size == (width, height) and width <= 640 and height <= 480, "Unexpected fixture size")
        rgb = image.convert("RGB")
        for name, color in (("move", (0, 191, 165)), ("click", (255, 98, 91))):
            x, y = target[name]["x"] - left, target[name]["y"] - top
            require(20 <= x < width - 20 and 20 <= y < height - 20, "Marker out of bounds")
            for dx in (-10, 0, 10):
                for dy in (-10, 0, 10):
                    pixel = rgb.getpixel((x + dx, y + dy))
                    require(all(abs(a-b) <= 6 for a, b in zip(pixel, color)), "Wrong marker color")
    return [width, height]


class Client:
    def __init__(self, proc, path, pid, operator):
        self.proc, self.path, self.pid = proc, path, pid
        self.operator = operator
        self.index = 0
        self.forms = set()
        self.desktop_pid = None
        self.expected_cursor = None

    async def settle(self):
        # Do not authorize input while a permission banner or capture border is over the fixture.
        previous = None
        n = 0
        async with asyncio.timeout(7):
            while n < 5:
                window = foreground(self.path, self.pid)
                require(cursor() == self.expected_cursor, "Pointer moved during approval")
                cover = overlapping(window, self.desktop_pid)
                if cover != previous and (cover or previous):
                    print("Overlap at gate",cover,flush=True)
                n = n+1 if not cover else 0
                previous = cover
                await asyncio.sleep(.12)

    async def send(self, message):
        self.proc.stdin.write(json.dumps({"jsonrpc":"2.0", **message}, separators=(",", ":")).encode()+b"\n")
        await self.proc.stdin.drain()

    async def call(self, method, params, permission=None):
        self.index += 1
        await self.send({"id": self.index, "method": method, "params": params})
        confirmed = False
        async with asyncio.timeout(TIMEOUT):
            while True:
                packet = await self.proc.stdout.readline()
                require(packet, "MCP closed unexpectedly")
                event = json.loads(packet)
                if event.get("method") == "elicitation/create":
                    request = event["params"]
                    require(not confirmed and permission and event["id"] not in self.forms
                            and request["mode"] == "form" and request["message"] == HEADER + permission
                            and request["requestedSchema"]["required"] == ["allow"],
                            "The prompt does not match this operation")
                    await self.settle()
                    foreground(self.path, self.pid)
                    answer = self.operator.pop(0)
                    require(answer == permission, "No operator decision for this exact action")
                    self.forms.add(event["id"])
                    await self.send({"id": event["id"], "result":{"action":"accept", "content":{"allow":True}}})
                    confirmed = True
                    continue
                if event.get("id") != self.index:
                    continue
                require("error" not in event, "MCP protocol error")
                result = event["result"]
                if result.get("isError"):
                    raise RuntimeError("MCP rejected the pending call")
                if permission:
                    require(confirmed, "Missing private consent form")
                return result

    async def tool(self, name, args, question=None):
        start = time.perf_counter()
        result = await self.call("tools/call", {"name": name, "arguments": args}, question)
        info = result.get("structuredContent") or json.loads(result["content"][0]["text"])
        if question and info.get("outcome") != "ran":
            # Error text is restricted to the adapter's fixed messages.
            note = info.get("note", "")
            safe = note if re.fullmatch(r"[A-Za-z .,()-]{1,160}", note) else "No diagnostic"
            print("Overlap on refusal",overlapping(foreground(self.path,self.pid),self.desktop_pid),flush=True)
            raise RuntimeError("Native transaction refused. " + safe)
        return result, info, elapsed(start)

    async def initialize(self):
        await self.call("initialize", {"protocolVersion":"2025-06-18","capabilities":{"elicitation":{"form":{}}},
                         "clientInfo":{"name":"vayun-window-test","version":"1"}})
        await self.send({"method":"notifications/initialized","params":{}})
        listing = await self.call("tools/list", {})
        require({v["name"] for v in listing["tools"]} == {"begin","task_status","observe","act","finish","stop","run_plan"},
                "Unexpected Drive tools")
        _, state, _ = await self.tool("task_status", {})
        require(state["phase"] == "idle", "Expected isolated idle Vayun")

def plan(target):
    move, click = ((target[k]["x"], target[k]["y"]) for k in ("move","click"))
    require(move != click and (click[0] - move[0], click[1] - move[1]) == (188, 0), "Invalid markers")
    return [
        ("move", {"version":1,"kind":"point","x":move[0],"y":move[1]}, ASK+f"computer.point({move})"),
        ("click", {"version":1,"kind":"click","x":click[0],"y":click[1]}, ASK+f"computer.click(at={click})"+NO_TEXT),
        ("type", {"version":1,"kind":"type","text":EXPECTED}, ASK+f'computer.type_text("{EXPECTED}")'),
    ]


async def run_plan(client, first, results):
    def check():
        current = foreground(client.path, client.pid)
        require(all(current[k] == first[k] for k in ("move","click","client","window","hwnd")), "Fixture moved")
        return current

    async def observe():
        check()
        result, _, ms = await client.tool("observe", {}, READ)
        size = verify_image(result, check())
        await client.settle()
        results.append(dict(task="observe", ms=ms, size=size))
        print("Verified fixture PNG and both colors", size, ms, "ms", flush=True)

    check()
    finished = False
    try:
        # Bind the cursor only after focus transfer and any setup overlays have ended.
        previous = cursor()
        client.expected_cursor = previous
        await asyncio.sleep(.8)
        require(cursor() == previous, "Mouse moved during the idle check")
        await observe()
        for index, (name, action, permission) in enumerate(plan(first)):
            before = check()
            require(before["clicks"] == int(index == 2) and not before["typedCount"]
                    and before["moves"] == int(index > 0), "Unexpected prior input")
            require(cursor() == previous, "Mouse moved after verification")
            _, _, ms = await client.tool("act", {"title":"Verify fixture "+name,
                                          "request_id":uuid4().hex,"action":action}, permission)
            await asyncio.sleep(.35)
            after = check()
            require(after["moves"] == 1 and after["clicks"] == int(index >= 1)
                    and after["typedCount"] == (len(EXPECTED) if index == 2 else 0)
                    and after["typedExact"] == (index == 2), "Unexpected fixture events after "+name)
            if index == 0:
                require(cursor() == (action["x"], action["y"]), "Move landed elsewhere")
            if index == 1:
                require(cursor() in (previous, (action["x"], action["y"])), "Mouse left fixture")
            previous = cursor()
            client.expected_cursor = previous
            print("Verified", name, ms, "ms", flush=True)
            results.append(dict(task=name, ms=ms))
            await observe()
        require(not client.operator and len(client.forms) == 7, "Extra or missing consent")
        _, status, ms = await client.tool("finish", {"summary":"Verified the isolated Windows input target"})
        require(status.get("outcome") == "done", "No completion")
        finished = True
        results.append(dict(task="finish", ms=ms))
    finally:
        if not finished:
            # Stop this task even on a mismatch. Never replay an uncertain input.
            try:
                await asyncio.wait_for(client.tool("stop", {}), 3)
            except Exception:
                pass


async def wait_for(condition, seconds=25):
    async with asyncio.timeout(seconds):
        while not condition():
            await asyncio.sleep(.1)


async def close(proc, seconds=6):
    if proc is None or proc.returncode is not None:
        return
    if proc.stdin:
        proc.stdin.close()
    try:
        await asyncio.wait_for(proc.wait(), seconds)
    except TimeoutError:
        proc.terminate()
        await proc.wait()


def environment(folder):
    env = {k:v for k, v in os.environ.items() if k.upper() in (
        "SYSTEMROOT","WINDIR","SYSTEMDRIVE","COMSPEC","TEMP","TMP","APPDATA","LOCALAPPDATA","USERPROFILE",
        "PATH","PROCESSOR_ARCHITECTURE","PROGRAMDATA","PROGRAMFILES","PROGRAMFILES(X86)","COMMONPROGRAMFILES",
        "SYSTEMDRIVE","PATHEXT","PSMODULEPATH","NUMBER_OF_PROCESSORS","PUBLIC","USERNAME","COMPUTERNAME",
    )}
    env.update(VAYUN_NATIVE_DRIVE="1", VAYUN_HOME=str(folder), VAYUN_MCP_FILE=str(folder / "mcp.json"),
               WEBVIEW2_USER_DATA_FOLDER=str(folder / "webview"), VAYUN_BRIDGE_DIR=str(RELEASE / "bridge"))
    return env


async def check_live(folder, decision):
    path = folder / "fixture.json"
    settings = dict(model=dict(provider="ollama",model="drive-only"), setupSeen=True, mcpEnabled=True,
                    mcpApprovals=True, showMascot=False, checkUpdates=False, backgroundInput=False,
                    keepHistory=False, confirmAll=True, pauseOnInput=True,shortcuts={"toggle":"Ctrl+Alt+Shift+F10"})
    (folder / "settings.json").write_text(json.dumps(settings),encoding="utf-8")
    env = environment(folder)
    flags = dict(cwd=folder,creationflags=subprocess.CREATE_NO_WINDOW,
                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
    target = await asyncio.create_subprocess_exec(
        str(TARGET), str(path),uuid4().hex[:12], env=env,**flags)
    desktop = mcp = None
    results = []
    try:
        env["VAYUN_FOREGROUND_PID"] = str(target.pid)
        start = time.perf_counter()
        desktop = await asyncio.create_subprocess_exec(str(EXE), env=env, **flags)
        await wait_for(lambda:(folder/"mcp.json").exists() or desktop.returncode is not None, 55)
        require(desktop.returncode is None, "Isolated desktop exited")
        print("Desktop ready",elapsed(start),"ms",flush=True)
        # Keep even the stdio launch well separated from the GUI launch.
        await asyncio.sleep(max(0, 31-(time.perf_counter()-start)))
        mcp = await asyncio.create_subprocess_exec(str(EXE),"--mcp","--tools","drive",
                    env=env,cwd=folder,creationflags=subprocess.CREATE_NO_WINDOW,
                    stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE,stderr=subprocess.DEVNULL,
                    limit=12*1024*1024)
        client = Client(mcp,path,target.pid,[])
        client.desktop_pid = desktop.pid
        await client.initialize()
        print("Drive isolated, idle, 7 tools",flush=True)
        _, start, ms = await client.tool("begin", {"goal":"Check the two test squares and Vayun42", "mode":"act"})
        require(start.get("task"), "Could not begin isolated task")
        print("Drive task accepted", ms, "ms", flush=True)
        results.append(dict(task="begin", ms=ms))
        await asyncio.sleep(2)
        Path(str(path)+".start").touch()
        await wait_for(lambda:path.exists() or target.returncode is not None)
        require(target.returncode is None, "Test window closed")
        print("Waiting for foreground",status(path)["title"],flush=True)
        await wait_for(lambda:status(path)["foreground"],90)
        await asyncio.sleep(.4)
        first = foreground(path,target.pid)
        blockers = overlapping(first,desktop.pid)
        print("Initial overlap",blockers,flush=True)
        await asyncio.sleep(5)
        current = foreground(path,target.pid)
        blockers = overlapping(current,desktop.pid)
        print("Settled overlap",blockers,flush=True)
        if blockers:
            await wait_for(lambda: not overlapping(foreground(path,target.pid),desktop.pid), 28)
        require(first == foreground(path,target.pid), "Unexpected change while settling")
        require(not first["moves"] and not first["clicks"] and not first["typedCount"], "Unexpected fixture state")
        if decision == OPERATOR:
            client.operator = [READ]
            for _, _, question in plan(first):
                client.operator.extend([question, READ])
        await run_plan(client, first, results)
        print("Live foreground acceptance passed",flush=True)
        return results
    finally:
        if path.exists():
            outcome=status(path)
            print("Target counters", {k:outcome.get(k) for k in ("moves","clicks","typedCount","typedExact","focusLosses")},flush=True)
        Path(str(path)+".stop").touch()
        await close(target)
        await close(mcp)
        if desktop is not None and desktop.returncode is None:
            desktop.terminate()
            await desktop.wait()
        await asyncio.sleep(1)


OPERATOR = "RUN " + uuid4().hex[:6]


def main():
    require(sys.platform=="win32" and EXE.is_file() and TARGET.is_file(), "Windows release required")
    require("VAYUN_TASK_POLICY" not in os.environ,"This probe does not support a task policy")
    print("Manual test only. The visible fixture will share four window images with this local client.",
          "The pointer moves to green, clicks red once and types Vayun42. No Enter. No image saved.",
          "An explicit operator decision is required for the seven private prompts. Esc cancels.",flush=True)
    require(sys.stdin.isatty(), "The operator must be present at the console")
    answer = input(f"Type {OPERATOR} to authorize this one plan or press Enter to stop. ").strip()
    require(answer==OPERATOR, "No operator permission for this test plan")
    build=ROOT / "build"
    with tempfile.TemporaryDirectory(dir=build,ignore_cleanup_errors=True) as folder:
        measurements=asyncio.run(check_live(Path(folder), answer))
    (build/"real-foreground.json").write_text(json.dumps(measurements, indent=2)+"\n",encoding="utf8")


if __name__=="__main__":
    main()
