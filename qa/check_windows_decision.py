"""Explicitly authorized Windows MCP acceptance check on a fixed isolated window.

Only accepts an operator's per-scenario grant for the bounded prompts below.
No keys, raw screen text, PNGs, MCP frames or endpoint tokens go into the report.
"""
import argparse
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

from PIL import Image, ImageChops

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_windows_foreground import (
    Client, EXE, HEADER, ROOT, USER, close, cursor, elapsed, environment, overlapping, require, wait_for,
)

APP = "vayun-decision-target"
TITLE = "Vayun decision check"
TARGET = ROOT / "build/fixture-target/debug" / (APP + ".exe")
MCP = ROOT / "build/launcher/vayun-mcp.exe"
MODEL = "gpt-6-luna"
CAPTURE = "Capture " + APP + " and share "
TAIL = " with the MCP client?"
OBS = CAPTURE + "the window image and text recognized locally from it" + TAIL
TREE = CAPTURE + "text recognized locally from the window image" + TAIL
IMAGE = CAPTURE + "the window image" + TAIL
CLICK = 'Allow this one action on the observed window? computer.app("' + APP + '").element({}).click() · OCR #{} at '
TYPES = {OBS: "observe", TREE: "ocr", IMAGE: "image"}


def verify_picture(result, saved):
    images = [v for v in result["content"] if v["type"] == "image"]
    require(len(images) == 1 and images[0]["mimeType"] == "image/png", "Expected a PNG")
    text = "\n".join(b["text"] for b in result["content"] if b["type"] == "text")
    require(f'App: "{APP}"; Visual: ' in text and "\nTree: full\n" in text, "No native OCR read")
    rows = re.findall(r"^(\d+) (?:visual|status) (.+)$", text, re.M)
    names = [label.casefold() for _, label in rows]
    require(names.count("open") == 1 and names.count("close") == 1, "Ambiguous fixture labels")
    # Windows OCR may also return the icon, title bar and window controls.
    # Only these client labels, their pixel markers and the target PID are relevant.
    current, absent = ("saved","ready") if saved else ("ready","saved")
    require(names.count(current)==1 and absent not in names,
            "Unexpected visible fixture status")
    idx = int(rows[names.index("open")][0])
    with Image.open(io.BytesIO(base64.b64decode(images[0]["data"], validate=True))) as image:
        w, h = image.size
        require(470 <= w <= 620 and 390 <= h <= 550, "Unexpected window dimensions")
        rgb = image.convert("RGB")
        def marker(color):
            masks = [ch.point(lambda v, to=c: 255 if abs(v-to) <= 6 else 0)
                     for ch, c in zip(rgb.split(), color)]
            return ImageChops.multiply(ImageChops.multiply(*masks[:2]), masks[2]).getbbox()
        green, red = marker((0,191,165)), marker((255,98,91))
        require(green and red and green[2]-green[0] == red[2]-red[0] == 240 and
                green[3]-green[1] == red[3]-red[1] == 76 and green[1]+100 == red[1],
                "Fixture geometry does not match")
        x, y = green[0]+120, green[1]+38
        require(abs(x-w//2) <= 10 and 130 <= y <= 235, "Unexpected green target")
        blue = rgb.getpixel((x+174, y+200))
        require(all(abs(a-b)<=6 for a,b in zip(blue, (36,95,248) if saved else (255,255,255))),
                "The independent Saved marker did not match")
    return idx, (x, y), (w, h)


def planned(index, vision):
    click = {"kind":"click", "title":"Open the green sample", "label":"OPEN", "element":index,
             "expect":{"kind":"tree_text","text":"Saved"}}
    if not vision:
        return click
    return {"kind":"choose", "goal":"Use OPEN only if its background is green, otherwise wait.",
            "options":[{"when":"The button labelled OPEN has a green background.", "action":click},
                       {"when":"OPEN has a red background.", "action":{
                           "kind":"wait","title":"Wait for a green target","seconds":0.2,
                           "expect":{"kind":"tree_text","text":"Green available"}}}]}


class LastInput(ct.Structure):
    _fields_ = [("size",wintypes.UINT),("time",wintypes.DWORD)]


def idle_since():
    value = LastInput(ct.sizeof(LastInput),0)
    require(USER.GetLastInputInfo(ct.byref(value)), "Cannot verify idle input")
    return value.time


class Checked(Client):
    latest = None
    reference = None
    click = None
    expected = None
    region = None
    clicked = False
    round = 0
    timed_target = None
    timer = None

    async def listen(self, target):
        async for line in target.stdout:
            self.latest = json.loads(line)

    def check(self, after=False):
        state = self.latest or {}
        hwnd = USER.GetForegroundWindow()
        owner = wintypes.DWORD()
        USER.GetWindowThreadProcessId(hwnd, ct.byref(owner))
        title = ct.create_unicode_buffer(80)
        require(hwnd and owner.value == self.pid and hwnd == state.get("hwnd"), "Fixture lost foreground")
        USER.GetWindowTextW(hwnd, title, len(title))
        require(title.value == state["title"] == TITLE and state["pid"] == self.pid and state["app"] == APP
                and state["foreground"] and not state["focusLosses"] and not state["closed"],
                "Fixture identity changed")
        require(state["round"] == self.round and not state["wrong"] and
                state["clicks"] == state["downs"] == state["ups"] == int(after)
                and state["saved"] == after and state["totalClicks"] == self.round - 1 + int(after),
                "Unexpected fixture events")
        if self.reference:
            require(all(state[k] == self.reference[k] for k in ("window","hwnd","client","open","close")),
                    "The test window moved")
        return state

    async def clear_view(self, initial=False):
        if self.clicked:
            await wait_for(lambda: self.latest.get("saved") or self.latest.get("closed"), 3)
        clear = 0
        prev = []
        async with asyncio.timeout(40 if initial else 9):
            while clear < 3:
                state = self.check(self.clicked)
                blockers = overlapping(state, self.desktop_pid)
                if blockers != prev:
                    print("Overlap (owner, full, transparent)",blockers,flush=True)
                    prev = blockers
                clear = 0 if blockers else clear+1
                await asyncio.sleep(.11)
        self.check(self.clicked)

    async def grant(self, event):
        fields = event["params"]
        require(self.expected and event["id"] not in self.forms and fields["mode"] == "form"
                and fields["requestedSchema"]["required"] == ["allow"], "Unexpected consent request")
        expected = self.expected.pop(0)
        question = fields["message"]
        if expected == "open":
            prefix = HEADER + CLICK.format(self.click, self.click)
            require(not self.clicked and question.startswith(prefix), "Action outside the grant")
            coords = re.fullmatch(r"\((\d{1,3}), (\d{1,3})\)", question[len(prefix):])
            require(coords and all(abs(int(n)-p)<=16 for n,p in zip(coords.groups(),self.region)),
                    "Click is outside the green label")
        else:
            require(question == HEADER + expected, "Unexpected capture request")
        if self.clicked and self.expected_cursor != cursor():
            await asyncio.sleep(.8)
        await self.clear_view()
        require(cursor() == self.expected_cursor or self.clicked, "Pointer moved unexpectedly")
        if self.clicked and self.expected_cursor != cursor():
            x, y = cursor()
            p = self.latest["open"]
            require(abs(x-p["x"])<=16 and abs(y-p["y"])<=16,"Pointer outside fixture")
            self.expected_cursor = (x,y)
        self.check(self.clicked)
        self.forms.add(event["id"])
        if self.timed_target and expected == TREE and self.timer is None:
            # A wait step observes the status change, it never sends any input.
            self.timer = asyncio.get_running_loop().call_later(1.4,self.timed_target.stdin.write,b"tick\n")
        self.clicked |= expected == "open"
        print("Checked operator grant",TYPES.get(expected,"OPEN"),len(self.forms),flush=True)
        await self.send({"id":event["id"], "result":{"action":"accept","content":{"allow":True}}})

    async def call(self, method, params, permission=None):
        self.expected = list(permission or [])
        self.index += 1
        await self.send({"id":self.index,"method":method,"params":params})
        async with asyncio.timeout(50):
            while True:
                line = await self.proc.stdout.readline()
                require(line, "MCP transport ended")
                event = json.loads(line)
                if event.get("method") == "elicitation/create":
                    await self.grant(event)
                    continue
                if event.get("id") == self.index:
                    if "error" in event or event["result"].get("isError"):
                        detail = event.get("result",{}).get("content",[{}])[0].get("text","")
                        if detail.startswith("Begin a Drive task first."):
                            print("No running task",flush=True)
                        raise RuntimeError("MCP rejected the request")
                    return event["result"]

    async def checked_tool(self, name, args, permissions):
        start = time.perf_counter()
        result = await self.call("tools/call", {"name":name, "arguments":args}, permissions)
        info = result.get("structuredContent") or json.loads(result["content"][0]["text"])
        if info.get("outcome") not in ("verified", "ran"):
            reason = info.get("reason",info.get("outcome","unknown"))
            if re.fullmatch("[a-z_]{1,60}",str(reason)):
                print("Stopped", name,reason,flush=True)
            raise RuntimeError("Check did not complete")
        require(not self.expected,"Missing private permission form")
        return result, info, elapsed(start)

    async def wait_status(self,target):
        self.expected_cursor = cursor()
        self.timed_target = target
        await self.clear_view(initial=True)
        before, _, obs = await self.checked_tool("observe", {"app":APP}, [OBS])
        _, _, size = verify_picture(before,False)
        require(not self.check()["timed"], "Premature timer")
        step = {"kind":"wait", "title":"Wait for sample completion","seconds":2.6,
                "expect":{"kind":"tree_text","text":"Saved"}}
        try:
            _, result, ms = await self.checked_tool("run_plan",
                {"app":APP, "steps":[step],"request_id":uuid4().hex},[TREE,TREE,TREE])
        finally:
            if self.timer:
                self.timer.cancel()
        require(result.get("complete") and result.get("verified")==result.get("total")==1,
                "Wait plan not verified")
        item, = result["steps"]
        require(item["kind"]=="wait" and item["result"]=="ok" and self.check()["timed"],"Wait not completed")
        state = item.get("decision_status")
        require(state in ("ready","unknown"),"Missing API status")
        print("Status returned",state,flush=True)
        after, _, checked = await self.checked_tool("observe", {"app":APP}, [OBS])
        require(verify_picture(after,True)[2]==size and self.check()["timed"], "No visible completion")
        require(state=="ready","The status adviser did not classify Saved as ready")
        return dict(mode="timer",before_ms=obs,plan_ms=ms,after_ms=checked,window_px=size,verified=1,
                    decision=state,clicks=0,focus_losses=0,visible_saved=True)

    async def one(self, mode):
        vision = mode=="vision"
        self.clicked = False
        self.expected_cursor = cursor()
        await self.clear_view(initial=True)
        before, _, obs = await self.checked_tool("observe", {"app":APP}, [OBS])
        self.click, self.region, size = verify_picture(before,False)
        self.check()
        permissions = [TREE] + ([IMAGE,IMAGE,TREE] if vision else []) + ["open",TREE]
        if mode == "api":
            permissions.append(TREE)
        _, result, ms = await self.checked_tool("run_plan",{
            "app":APP, "steps":[planned(self.click,vision)], "request_id":uuid4().hex},permissions)
        require(self.clicked and result.get("complete") and result.get("verified")==result.get("total")==1,
                "The plan was not verified")
        item, = result["steps"]
        require(item["result"]=="ok", "The selected step failed")
        field = {"builtin":"local_status","api":"decision_status","vision":"choice"}[mode]
        if item.get(field) in ("ready","unknown","blocked","loading"):
            print("Returned status",item[field],flush=True)
        require(item.get(field)==(1 if vision else "ready"), "No matching decision result")
        await self.clear_view()
        after, _, checked = await self.checked_tool("observe", {"app":APP}, [OBS])
        require(verify_picture(after,True)[2]==size,"Window resized")
        state = self.check(True)
        return dict(mode=mode, before_ms=obs, plan_ms=ms, after_ms=checked, window_px=size,
                    verified=1,decision=item[field],clicks=state["clicks"],focus_losses=state["focusLosses"],
                    visible_saved=True)



def configure(folder, mode, provider):
    settings = dict(model=dict(provider="ollama", model="drive-only"), setupSeen=True, mcpEnabled=True,
                    privateMode=False, mcpApprovals=True, showMascot=False, checkUpdates=False,
                    backgroundInput=False, keepHistory=False, confirmAll=True, pauseOnInput=True,
                    shortcuts={"toggle":"Ctrl+Alt+Shift+F10"}, localDecisionModel=True,
                    decisionProvider="builtin" if mode == "builtin" else provider,
                    decisionVision=mode=="vision", decisionAddress="", decisionModel=MODEL)
    pending = folder / "next.json"
    pending.write_text(json.dumps(settings), encoding="utf-8")
    pending.replace(folder / "settings.json")


async def check_live(folder, modes, provider):
    env = environment(folder)
    env.pop("VAYUN_NATIVE_DRIVE", None)
    # Destination and image sharing are bound when the MCP hub starts.
    # Status-only steps never request an image from the provider.
    configure(folder,"vision" if "vision" in modes else modes[0],provider)
    io_flags = dict(cwd=folder, creationflags=subprocess.CREATE_NO_WINDOW, env=env,
                    stderr=subprocess.DEVNULL, stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE, limit=12*1024*1024)
    target = await asyncio.create_subprocess_exec(str(TARGET), **io_flags)
    desktop = mcp = client = listener = None
    active = False
    results = []
    try:
        env["VAYUN_FOREGROUND_PID"] = str(target.pid)
        start = time.perf_counter()
        desktop = await asyncio.create_subprocess_exec(str(EXE), env=env, cwd=folder,
                     creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        await wait_for(lambda:(folder/"mcp.json").exists() or desktop.returncode is not None, 55)
        require(desktop.returncode is None, "Isolated desktop exited")
        gui_ms = elapsed(start)
        print("Desktop ready",gui_ms,"ms",flush=True)
        await asyncio.sleep(max(0,31-(time.perf_counter()-start)))
        started = time.perf_counter()
        mcp = await asyncio.create_subprocess_exec(str(MCP),"--mcp","--tools","drive",**io_flags)
        client = Checked(mcp,None,target.pid,list(modes))
        client.desktop_pid = desktop.pid
        listener = asyncio.create_task(client.listen(target))
        await client.initialize()
        mcp_ms = elapsed(started)
        print("Drive isolated, idle, 7 tools",mcp_ms,"ms",flush=True)
        for i, mode in enumerate(modes,1):
            require(client.operator and client.operator.pop(0)==mode, "No grant for this round")
            if i > 1:
                client.check(True)
            client.round = i
            print("Waiting for",TITLE,"round",i,mode,flush=True)
            target.stdin.write(b"show\n" if i==1 else b"next\n")
            await target.stdin.drain()
            if i == 1:
                await wait_for(lambda: client.latest or target.returncode is not None)
                first = client.latest or {}
                require(first.get("pid")==target.pid and first.get("title")==TITLE and
                        first.get("app")==APP and not first["focusLosses"],"Unexpected initial window")
                hwnd = wintypes.HWND(first["hwnd"])
                owner = wintypes.DWORD()
                USER.GetWindowThreadProcessId(hwnd,ct.byref(owner))
                require(owner.value==target.pid, "Unexpected owner")
                print("Initial focus",first["foreground"],flush=True)
            await wait_for(lambda: target.returncode is not None or
                           (client.latest and (client.latest.get("focusLosses") or
                            (client.latest.get("round")==i and client.latest["foreground"]))),160)
            require(target.returncode is None,"Fixture closed")
            await asyncio.sleep(.75)
            if i==1:
                client.reference = client.check()
                # Wait for activation and unrelated input to settle BEFORE requesting any work.
                # Never resume a paused task or retry a command.
                last = idle_since()
                stable = 0
                async with asyncio.timeout(65):
                    while stable < 18:
                        await asyncio.sleep(.25)
                        client.check()
                        tick = idle_since()
                        stable = stable+1 if tick==last else 0
                        last = tick
                _, result, begin_ms = await client.tool("begin", {"goal":"Verify green OPEN and Saved on the sample window",
                                                                 "mode":"act"})
                require(result.get("task"), "Could not begin isolated task")
                active = True
                await asyncio.sleep(2)
            _, status, _ = await client.tool("task_status", {})
            if status.get("phase") in ("paused","idle","working","waiting","starting"):
                print("MCP phase",status["phase"],flush=True)
            require(status.get("phase")=="working","Task not working")
            if i==1:
                print("Startup focus transitions",client.check()["startupLosses"],flush=True)
                target.stdin.write(b"test\n")
                await target.stdin.drain()
                await wait_for(lambda: client.latest.get("testing"),3)
                await asyncio.sleep(.95)
            require(client.check()["testing"], "Test has not started")
            record = await (client.wait_status(target) if mode=="timer" else client.one(mode))
            results.append(record)
            print(json.dumps(record),flush=True)
            (ROOT / "build" / ("verified-"+mode+".json")).write_text(
                json.dumps(record,indent=2)+"\n",encoding="utf8")
        _, done, finish_ms = await client.tool("finish", {"summary":"Verified the isolated sample window"})
        require(done.get("outcome")=="done","No completion")
        active = False
        return dict(provider=provider if set(modes)-{"builtin"} else "builtin", desktop_ms=gui_ms,
                    mcp_ms=mcp_ms, begin_ms=begin_ms, finish_ms=finish_ms,
                    permissions=len(client.forms), rounds=results)
    finally:
        if client and client.latest:
            print("Fixture counters", {k:client.latest.get(k) for k in
                  ("round","clicks","totalClicks","wrong","focusLosses","saved")},flush=True)
        if active:
            try:
                await asyncio.wait_for(client.tool("stop",{}),3)
            except Exception:
                pass
        await close(target)
        if listener:
            listener.cancel()
            await asyncio.gather(listener,return_exceptions=True)
        await close(mcp)
        if desktop is not None and desktop.returncode is None:
            desktop.terminate()
            await desktop.wait()
        await asyncio.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("modes", nargs="+", choices=["builtin","api","vision","timer"])
    parser.add_argument("--provider", choices=["openai-decisions","openai"], default="openai-decisions")
    args = parser.parse_args()
    require(not {"builtin","timer"}.intersection(args.modes) or len(args.modes)==1,
            "Run the local and wait-only scenarios in separate profiles")
    require(len(set(args.modes))==len(args.modes),"Only one attempt per selected scenario")
    require(sys.platform=="win32" and all(p.is_file() for p in (EXE,MCP,TARGET)), "Windows build required")
    require("VAYUN_TASK_POLICY" not in os.environ,"No external task policy supported")
    online = bool(set(args.modes)-{"builtin"})
    timed = args.modes == ["timer"]
    print("Read Vayun decision check and wait for Saved without clicks." if timed else
          "Manual test. Read only Vayun decision check, OCR it, click green OPEN once per round, verify Saved.",
          "Esc cancels.",flush=True)
    if online:
        print("Send only sample status or the test window and option descriptions to OpenAI",
              MODEL,args.provider,"with the saved key. API charges may apply.",flush=True)
    require(sys.stdin.isatty(), "An operator must authorize each run at the console")
    grant = "RUN " + uuid4().hex[:8]
    print("Scenarios", ", ".join(args.modes))
    require(input("Type "+grant+" for this plan or press Enter to stop. ").strip()==grant,
            "Missing operator permission")
    build = ROOT / "build"
    with tempfile.TemporaryDirectory(dir=build,ignore_cleanup_errors=True) as folder:
        report = asyncio.run(check_live(Path(folder),args.modes,args.provider))
    (build / ("real-check-"+"-".join(args.modes)+".json")).write_text(
        json.dumps(report,indent=2)+"\n",encoding="utf8")


if __name__=="__main__":
    main()
