"""Check a Windows native Drive executable over stdio against a disposable loopback app."""

import asyncio
from contextlib import asynccontextmanager
import json
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_drive import ACT, PLAN, TOOLS, TREE
from bench_mcp_handoff import BUILD, Client, FakeApp, isolated, until
from check_mcp_handoff import question, submit

BOTH = TOOLS[:-2] + ("run_task", "set_mode") + TOOLS[-2:]
CLICK = dict(version=1, kind="click", x=12, y=34)
PICTURE = dict(type="image", mimeType="image/png",
               data="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")


@asynccontextmanager
async def sandbox():
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        async with FakeApp() as app:
            yield app, isolated(Path(tmp), app, native=True)


@asynccontextmanager
async def command(exe, env, *args):
    # Real screenshots can exceed asyncio's 64 KiB default line limit.
    c = Client(await asyncio.create_subprocess_exec(
        str(exe), "--mcp", *args, stdin=-1, stdout=-1, stderr=-1, limit=9 * 1024**2,
        cwd=env["VAYUN_HOME"], env=env, creationflags=subprocess.CREATE_NO_WINDOW))
    try:
        yield c
    finally:
        if c.proc.returncode is None:
            c.proc.kill()
            await asyncio.wait_for(c.proc.communicate(), 5)


@asynccontextmanager
async def client(exe, env, *, tools="drive", forms=False):
    args = () if tools is None else ("--tools", tools)
    async with command(exe, env, *args) as c:
        contract = await c.init({"elicitation": {"form": {}}} if forms else {},
                                expected=TOOLS if tools == "drive" else BOTH)
        for tool in contract["tools"]:
            fields = tool["inputSchema"].get("properties", {})
            assert not {"form_call", "challenge", "allow", "decision"}.intersection(fields)
            if tool["name"] == "act":
                assert {"title", "code", "action", "request_id"} <= fields.keys()
        yield c
        await c.close()


async def begin(c, app):
    result = await c.call("begin", goal="ทดสอบ", mode="act")
    assert result == dict(task=app.task, mode="act", phase="working")
    assert app.received[-1] == dict(type="begin", text="ทดสอบ", mode="act")


async def pending(c, fake, request, name, **args):
    count = len(fake.received)
    await c.send(id=request, method="tools/call", params=dict(name=name, arguments=args))
    await until(lambda: len(fake.received) > count)
    sent = fake.received[count]
    assert sent["type"] == ("plan_step" if name == "run_plan" else "step")
    assert sent["task"] == fake.task and "request_id" not in sent
    assert not args.get("request_id") or args["request_id"] not in str(sent)
    return sent


def status(result):
    assert not result.get("isError") and result["content"][0]["type"] == "text"
    return json.loads(result["content"][0]["text"])


async def reply(c, request, *blocks):
    message = await c.read()
    assert message["id"] == request
    result = message["result"]
    assert result["content"][1:] == list(blocks)
    return status(result)


async def refused(c, fake, name, **args):
    before = len(fake.received)
    result = await c.request("tools/call", name=name, arguments=args)
    assert result.get("isError") or status(result)["outcome"] == "not_run", name
    assert len(fake.received) == before, name


async def duplicate(c, label):
    result = await c.request("tools/call", name="act",
                             arguments=dict(title="Click", code=ACT, request_id=label))
    assert status(result)["outcome"] == "not_run" and len(result["content"]) == 1
    assert label not in str(result)
    plan = await c.call("run_plan", app="Notes", steps=[PLAN], request_id=label)
    assert plan["outcome"] == "not_run" and not plan["complete"] and plan["verified"] == 0
    assert label not in str(plan)


async def wait_phase(c, phase):
    # The app event and the client's task_status request travel on different pipes.
    async with asyncio.timeout(4):
        while (await c.call("task_status"))["phase"] != phase:
            await asyncio.sleep(.01)


async def filters(exe):
    async with sandbox() as (app, env):
        for tools in (None, "drive,handoff"):
            async with client(exe, env, tools=tools) as c:
                assert await c.request("ping") == {}
        for args in [("--tools",), ("--tools", " , "), ("--tools", "drive,unknown")]:
            async with command(exe, env, *args) as c:
                stdout, _ = await asyncio.wait_for(c.proc.communicate(b""), 8)
                assert c.proc.returncode == 2 and not stdout, args
        assert not app.first_lines
        async with client(exe, env) as c:
            await refused(c, app, "run_task", text="Test", mode="dry")
            await refused(c, app, "set_mode", mode="guide")
    print("Default, combined, Drive-only and invalid tool selections passed")


async def actions(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        await begin(c, app)
        for args in [
            dict(code="import math"), dict(code=ACT + "\ncomputer.read()"), dict(code="computer.click(12, 34)"),
            dict(code="computer.click(at=(6 + 6, 34))"), dict(code="computer.click(at=position)"),
            dict(code=ACT, action=CLICK), dict(action=dict(CLICK, version=2)),
            dict(action=dict(CLICK, allow=True)), dict(code=ACT, request_id="not valid"),
        ]:
            await refused(c, app, "act", title="Click", **args)

        look = await pending(c, app, "look", "observe", app="Notes")
        assert look["code"] in ('computer.app("Notes").read()', "computer.app('Notes').read()")
        assert "form_call" not in look
        tree = dict(type="text", text="พร้อม")
        await app.answer_step(look["id"], content=[tree, PICTURE])
        expected = dict(task=app.task, phase="working", outcome="ran")
        assert await reply(c, "look", tree, PICTURE) == expected
        for label, args in [("literal-1", dict(code=ACT)), ("typed-1", dict(action=CLICK))]:
            sent = await pending(c, app, label, "act", title="Click", request_id=label, **args)
            assert sent["code"] == ACT and sent["title"] == "Click"
            await app.answer_step(sent["id"], content=[PICTURE])
            assert await reply(c, label, PICTURE) == expected
            await duplicate(c, label)
        assert [m["type"] for m in app.received] == ["begin", "step", "step", "step"]
    print("Unsafe input refusal, app screenshot, literal and typed clicks and shared request IDs passed")


async def cancellation(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        await begin(c, app)
        for name, args in [("act", dict(title="Click", code=ACT)), ("run_plan", dict(app="Notes", steps=[PLAN]))]:
            label = "cancel-" + name
            old = await pending(c, app, "old", name, request_id=label, **args)
            await c.send(method="notifications/cancelled", params=dict(requestId="old"))
            message = await c.read()
            assert message["id"] == "old" and message["error"]["message"] == "Request cancelled"
            await duplicate(c, label)
            fresh = await pending(c, app, "fresh", "observe")
            assert fresh["id"] != old["id"] and fresh["code"] == "computer.read()"
            await app.answer_step(old["id"], content=[PICTURE])
            text = dict(type="text", text="Current")
            await app.answer_step(fresh["id"], content=[text])
            assert (await reply(c, "fresh", text))["outcome"] == "ran"
            await duplicate(c, label)
        assert [m["type"] for m in app.received] == ["begin", "step", "step", "plan_step", "step"]
    print("Cancellation retained reservations and stale step replies never reached the new observe")


async def recovery(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        await begin(c, app)
        step = await pending(c, app, "act", "act", title="Click", code=ACT, request_id="cmd1")
        await app.answer_step(step["id"], note="No complete observation")
        assert (await reply(c, "act"))["note"]
        for n, block in enumerate((dict(type="text", text=" "), dict(type="text", text="Uncertain"))):
            await refused(c, app, "act", title="Click", code=ACT)
            look = await pending(c, app, f"check{n}", "observe", app="Notes")
            assert look["code"] == 'computer.app("Notes").read(full=True)'
            await app.answer_step(look["id"], content=[block], note="Incomplete" if n else "")
            assert (await c.read())["id"] == f"check{n}"
        await refused(c, app, "act", title="Click", code=ACT)
        look = await pending(c, app, "fresh", "observe", app="Notes")
        # Exercise a reply larger than the stdio input limit, with synthetic bytes only.
        large = dict(PICTURE, data="AAAA" * (7 * 1024**2 // 4))
        await app.answer_step(look["id"], content=[large])
        assert (await reply(c, "fresh", large))["outcome"] == "ran"
        await duplicate(c, "cmd1")
        step = await pending(c, app, "next", "act", title="Click", code=ACT, request_id="cmd2")
        await app.answer_step(step["id"])
        assert (await reply(c, "next"))["outcome"] == "ran"
    print("A warning or blank result never unlocked input and large screenshots crossed the pipe")


async def preferences(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        await begin(c, app)
        prefs = Path(env["VAYUN_HOME"]) / "settings.json"
        settings = {"localDecisionModel": True, "mcpEnabled": True, "privateMode": False}
        invalid = dict(settings, decisionProvider="custom", decisionModel="helper", decisionAddress="")
        prefs.write_text(json.dumps(invalid), encoding="utf8")
        report = await c.call("run_plan", app="Notes", steps=[PLAN], request_id="unavailable")
        assert report["outcome"] == "not_run" and not app.steps()
        prefs.write_text(json.dumps(dict(settings, localDecisionModel=False)), encoding="utf8")
        choice = dict(kind="choose", goal="Pick one", options=[dict(when="Ready", action=PLAN)] * 2)
        report = await c.call("run_plan", app="Notes", steps=[PLAN, choice], request_id="choose")
        assert report["outcome"] == "not_run" and not app.steps()
        read = await pending(c, app, "plan", "run_plan", app="Notes", steps=[PLAN], request_id="ordinary")
        prefs.write_text(json.dumps(settings), encoding="utf8")
        await app.answer_step(read["id"], content=[dict(type="text", text=TREE)])
        ended = await c.read()
        assert ended["id"] == "plan" and not ended["result"]["structuredContent"]["complete"]
        assert len(app.steps()) == 1
    print("An unsupported or newly enabled adviser stopped the plan before input")


async def early_pause(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        app.answers = False
        await c.send(id="begin", method="tools/call", params=dict(name="begin", arguments=dict(goal="Pause")))
        await until(lambda: len(app.received) == 1)
        await app.begin()
        await app.emit("paused", reason="User input")
        await app.raw(json.dumps(dict(type="accepted", task=app.task)))
        response = await c.read()
        assert response["result"]["structuredContent"]["phase"] == "paused"
        await refused(c, app, "act", title="Click", code=ACT)
        await app.emit("resumed")
        await wait_phase(c, "working")
        observed = await pending(c, app, "read", "observe")
        await app.answer_step(observed["id"], content=[PICTURE])
        assert (await reply(c, "read", PICTURE))["outcome"] == "ran"
    print("A pause before acceptance preserved ownership without authorizing input")


async def skipped(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        await begin(c, app)
        act = await pending(c, app, "skip", "act", title="Click", code=ACT)
        await app.emit("confirm", question="Continue?")
        await wait_phase(c, "waiting_for_user")
        await app.answer_step(act["id"], outcome="not_run", note="Skipped")
        result = await reply(c, "skip")
        assert result["outcome"] == "not_run" and result["phase"] == "working", result
        observed = await pending(c, app, "read", "observe")
        await app.answer_step(observed["id"], content=[PICTURE])
        assert (await reply(c, "read", PICTURE))["outcome"] == "ran"
        assert (await c.call("stop"))["phase"] == "stopped"
    print("Skip ended only the matching confirmation and left observation available")


async def ownership(exe):
    async with sandbox() as (app, env), client(exe, env) as c:
        async with client(exe, env) as peer:
            assert await peer.call("task_status") == {"phase": "idle"}
            await begin(c, app)
            await wait_phase(peer, "working")
            busy = await peer.request("tools/call", name="begin", arguments=dict(goal="Other"))
            assert busy.get("isError")
            await refused(peer, app, "act", title="Click", code=ACT)
            await refused(peer, app, "observe")
            await refused(peer, app, "run_plan", app="Notes", steps=[PLAN], request_id="peer-1")
            await refused(peer, app, "finish", summary="Other")
            await app.emit("paused", reason="User input")
            await wait_phase(c, "paused")
            await refused(c, app, "act", title="Click", code=ACT)
            await app.emit("resumed")
            await wait_phase(c, "working")
            await pending(c, app, "pending", "act", title="Click", code=ACT)
            assert (await peer.call("stop"))["phase"] == "stopped"
            stopped = await reply(c, "pending")
            assert stopped["phase"] == "stopped" and stopped["outcome"] == "stopped_by_user"
            assert len(app.steps()) == 1
    print("Broadcasts granted no Drive ownership, pause blocked input and a peer could stop")


async def forms(exe):
    async with sandbox() as (app, env), client(exe, env, forms=True) as c:
        await begin(c, app)
        step = await pending(c, app, "ask", "act", title="Click", code=ACT)
        foreign = await question(c, app, step, "foreign-challenge", task="another")
        await until(lambda: len(app.received) == 3)
        assert app.received[-1] == dict(type="form_result", **foreign, decision="local")
        own = await question(c, app, step, "current-challenge")
        await submit(c, own, True)
        await until(lambda: len(app.received) == 4)
        assert app.received[-1] == dict(type="form_result", **own, decision="allow")
        await app.answer_step(step["id"])
        assert (await reply(c, "ask"))["outcome"] == "ran"
        new = await pending(c, app, "next", "act", title="Click", code=ACT)
        assert new["form_call"] != step["form_call"]
        stale = await question(c, app, step, "expired-challenge")
        await until(lambda: len(app.received) == 6)
        assert app.received[-1] == dict(type="form_result", **stale, decision="local")
        await app.drop_clients()
        lost = await reply(c, "next")
        assert lost["phase"] == "lost" and lost["outcome"] in ("failed", "lost")
        assert (await c.call("task_status"))["phase"] == "lost"
        assert len(app.first_lines) == 2 and len(app.received) == 6
    print("Forms required the current task and call, and disconnect never replayed input")


async def exercise(exe):
    BUILD.mkdir(exist_ok=True)
    for check in (filters, actions, cancellation, recovery, preferences, ownership, forms, skipped, early_pause):
        await check(exe)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(asyncio.wait_for(exercise(Path(sys.argv[1]).resolve(strict=True)), 90))
