"""Cross-check handoff stdio, request ownership and disconnects on synthetic clients only."""
import asyncio
from contextlib import asynccontextmanager
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_handoff import BUILD, CONTRACT, FakeApp, isolated, launch, sample, until


@asynccontextmanager
async def session(exe, native, modes, version="2025-11-25", **options):
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        async with FakeApp(**options) as app:
            env = isolated(Path(tmp), app, native)
            client = await launch(exe, env)
            try:
                contract = await client.init(modes, version)
                assert contract == json.loads(CONTRACT.read_text(encoding="utf8"))
                yield client, app, env
                await client.close(legacy_late_reply=not native and modes == {"elicitation": {}})
            finally:
                await client.cleanup()


async def begin(c, app, request):
    before = len(app.received)
    await c.send(id=request, method="tools/call",
                 params=dict(name="run_task", arguments=dict(text="Test", mode="dry")))
    await until(lambda: len(app.received) > before)
    return app.received[-1]


async def question(c, app, started, challenge, task=None):
    identity = dict(form_call=started["form_call"], task=task or app.task, id="step", challenge=challenge)
    await app.raw(json.dumps(dict(type="ask_form", **identity, question="อนุญาต /Users/Example/a ?")))
    return identity


async def submit(c, identity, decision):
    prompt = await c.read()
    assert prompt["method"] == "elicitation/create"
    assert "ขออนุญาต" in prompt["params"]["message"]
    assert "Example" not in str(prompt) and identity["form_call"] not in str(prompt)
    assert identity["challenge"] not in str(prompt)
    await c.send(id=prompt["id"], result=dict(action="accept", content={"allow": decision}))
    return prompt["id"]


async def exercise(exe, native):
    async with session(exe, native, {"elicitation": {"form": {}}}, answers=False) as (c, app, _):
        started = await begin(c, app, "run")
        # The original app may send the first confirmation before its acceptance.
        task = await app.begin()
        identity = await question(c, app, started, "first-challenge")
        await app.raw(json.dumps(dict(type="accepted", task=task)))
        await submit(c, identity, True)
        await until(lambda: len(app.received) == 2)
        assert app.received[-1] == dict(type="form_result", **identity, decision="allow")
        await app.step(1, "เปิด /Users/Example/a")
        identity = await question(c, app, started, "second-challenge")
        await submit(c, identity, False)
        await until(lambda: len(app.received) == 3)
        assert app.received[-1] == dict(type="form_result", **identity, decision="skip")
        await app.done("done")
        result = await c.read()
        assert result["id"] == "run"
        assert result["result"]["structuredContent"] == dict(
            task=task, steps=["เปิด ~/a"], summary="done", outcome="done")
    print("Early approval, second refusal, scoped answers and path redaction passed")

    async with session(exe, native, {"elicitation": {}}, "2025-06-18") as (c, app, _):
        started = await begin(c, app, 100)
        identity = await question(c, app, started, "cancel-challenge")
        prompt = await c.read()
        assert prompt["method"] == "elicitation/create"
        await c.send(method="notifications/cancelled", params={"requestId": 100})
        await until(lambda: len(app.received) == 2)
        assert app.received[-1] == dict(type="form_result", **identity, decision="local")
        await c.send(id=prompt["id"], result=dict(action="accept", content={"allow": True}))
        await c.send(id=101, method="tools/call", params=dict(name="stop", arguments={}))
        cancelled = False
        for _ in range(3):
            message = await c.read()
            if message.get("id") == 100:
                assert message["error"]["code"] == 0 and message["error"]["message"] == "Request cancelled"
                cancelled = True
                continue
            if message.get("id") == 101:
                assert message["result"]["structuredContent"]["phase"] == "stopped"
                break
            if not native and message.get("method") == "notifications/message":
                # FastMCP logs the late answer after disposing of the original request.
                continue
            assert message.get("method") == "notifications/cancelled"
        else:
            raise AssertionError("no stop reply")
        assert cancelled
        assert [r["type"] for r in app.received] == ["run_task", "form_result", "stop"]
    print("Owner cancellation, local fallback, stale answers and stop passed")

    for caps, version in [({}, "2024-11-05"), ({"elicitation": {"url": {}}}, "2025-11-25")]:
        async with session(exe, native, caps, version) as (c, app, _):
            assert await c.call("set_mode", mode="guide") == {"mode":"guide"}
            await until(lambda: len(app.received) == 1)
            assert app.received[0] == dict(type="set_mode", mode="guide")
            assert "form_call" not in await begin(c, app, "pending")
            await app.drop_clients()
            response = await c.read()
            assert response["id"] == "pending"
            assert response["result"]["structuredContent"]["outcome"] == "lost"
            assert (await c.call("task_status"))["phase"] == "lost"
            assert len(app.first_lines) == 2 and len(app.received) == 2
    print("No forms, URL-only client, link loss and reconnect without retry passed")

    async with session(exe, native, {}, greeting='{"type":"rejected"}') as (c, app, _):
        failed = await c.request("tools/call", name="run_task", arguments=dict(text="sample"))
        assert failed["isError"] and not app.received and app.token not in str(failed)
    print("Refused greeting sent no commands")

    if native:
        async with session(exe, native, {}, greeting=None) as (c, app, _):
            await c.send(id="slow", method="tools/call",
                         params=dict(name="run_task", arguments=dict(text="test", mode="dry")))
            await until(lambda: app.clients == 1)
            await c.send(method="notifications/cancelled", params=dict(requestId="slow"))
            reply = await asyncio.wait_for(c.read(), 2)
            assert reply["id"] == "slow" and reply["error"]["message"] == "Request cancelled"
            await app.raw(json.dumps(dict(type="hello")))
            await until(lambda: not app.clients)
            assert not app.received and await c.request("ping") == {}
        print("Cancellation before hello dispatched nothing")

    async with session(exe, native, {"elicitation":{"form":{}}}) as (c, app, env):
        assert (await c.call("run_task", text="test", mode="dry", wait=False))["phase"] == "working"
        assert "form_call" not in app.received[-1]
        other = await launch(exe, env)
        try:
            await other.init({})
            refused = await other.request("tools/call", name="run_task", arguments=dict(text="other"))
            assert refused["isError"] and app.busy
            await other.call("stop")
            await until(lambda: not app.busy)
            await other.close()
        finally:
            await other.cleanup()
        assert [r["type"] for r in app.received] == ["run_task", "run_task", "stop"]
    print("Detached task, competing client and cross-client stop passed")

    async with session(exe, native, {}) as (c, app, _):
        await begin(c, app, 22)
        _, pids = sample([c.proc.pid])
        # Simulate a broken pipe while a request is outstanding, with no further input from us.
        c.proc.stdin.close()
        await asyncio.wait_for(c.proc.wait(), 8)
        await until(lambda: app.clients == 0)
        await asyncio.sleep(.25)
        assert not sample(pids)[1] and len(app.received) == 1
    print("EOF during a pending handoff left no running descendants")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(asyncio.wait_for(exercise(Path(sys.argv[1]).resolve(strict=True), "--native" in sys.argv), 90))
