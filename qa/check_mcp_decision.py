"""Exercise native Drive decisions over stdio and FakeApp only. Never execute received code."""

import asyncio
from contextlib import asynccontextmanager
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench_mcp_decision import BUILD, CAPTION, FIXED, FRAME, READ, SCRIPTS, VISUAL, step, tree
from check_mcp_drive import PICTURE, begin, client, refused, sandbox, until

SAVED = dict(mcpEnabled=True, localDecisionModel=True, privateMode=False, decisionVision=True,
             decisionProvider="openai-decisions", decisionModel="gpt-6-luna")
VISION = SCRIPTS["vision"]
STATUS = SCRIPTS["external"]
OTHER_PIXEL = dict(PICTURE, data="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNgYAAA"
                   "AAMAASsJTYQAAAAASUVORK5CYII=")


class Replay:
    """Consume exactly one command per expected entry, including model requests."""

    def __init__(self, c, app, env):
        self.c, self.app = c, app
        self.path = Path(env["VAYUN_HOME"]) / "settings.json"
        self.count = 1  # begin() checked the first command.
        self.ids = set()
        self.previous = None

    def save(self, **changes):
        self.path.write_text(json.dumps(SAVED | changes), encoding="utf8")

    async def start(self, steps):
        await self.c.send(id="plan", method="tools/call", params=dict(
            name="run_plan", arguments=dict(app="Display", steps=steps, request_id="batch")))

    async def take(self, entry, content=None):
        expected, answer = entry
        await until(lambda: len(self.app.received) > self.count, timeout=4)
        msg = self.app.received[self.count]
        self.count += 1
        identity = msg["id"]
        assert identity and identity not in self.ids and identity != "batch"
        self.ids.add(identity)
        fields = dict(expected, task=self.app.task, id=identity)
        if expected["type"] == "plan_step":
            assert msg == fields, self.count
            self.previous = identity
            await self.app.answer_step(identity, content=answer if content is None else content)
        else:
            assert msg == dict(fields, step=self.previous), self.count
            return dict(answer, task=self.app.task, id=identity)

    async def steps(self, entries):
        for entry in entries:
            assert entry[0]["type"] == "plan_step"
            await self.take(entry)

    async def ask(self, case, n=1):
        if case == "vision":
            await self.start(VISUAL[:n])
            await self.steps(VISION[:3])
            return await self.take(VISION[3])
        await self.start(FIXED[:n])
        await self.steps(STATUS[:4])
        return await self.take(STATUS[4])

    async def send(self, message):
        await self.app.raw(json.dumps(message))

    async def result(self, verified=0, timeout=5):
        response = await asyncio.wait_for(self.c.read(), timeout)
        assert response["id"] == "plan" and not response["result"].get("isError")
        result = response["result"]
        report = result["structuredContent"]
        block, = result["content"]
        assert json.loads(block["text"]) == report and report["task"] == self.app.task
        assert report["verified"] == verified and report["complete"] is bool(verified)
        if verified:
            assert report["outcome"] == "verified" and report["total"] == verified
        else:
            assert report["outcome"] in ("not_run", "incomplete", "stopped_by_user")
        for private in (SAVED["decisionModel"], VISUAL[0]["goal"], FRAME[1]["data"], "Tree: full", "Test draft"):
            assert private not in str(response)
        return report


@asynccontextmanager
async def session(exe):
    async with sandbox() as (app, env):
        async with client(exe, env, tools="drive") as c:
            await begin(c, app)
            run = Replay(c, app, env)
            run.save()
            yield run
        # Wait for EOF before counting. This also catches late or retried commands.
        await until(lambda: not app.clients)
        assert len(app.first_lines) == 1 and len(app.received) == run.count


async def preflight(exe):
    async with session(exe) as run:
        for i, patch in enumerate([dict(privateMode=True), dict(decisionVision=False), dict(decisionVision=1),
                                   dict(mcpEnabled=False), dict(localDecisionModel=False),
                                   dict(decisionProvider="builtin"), dict(decisionModel="two words")]):
            run.save(**patch)
            await refused(run.c, run.app, "run_plan", app="Display", steps=[FIXED[0], VISUAL[0]],
                          request_id=f"disabled-{i}")
        run.save()
        for key in ("decisionModel", "decisionVision", "decisionProvider"):
            await refused(run.c, run.app, "run_plan", app="Display", steps=VISUAL[:1],
                          request_id=key, **{key: SAVED[key]})
        first, second = VISUAL[0]["options"]
        typed = dict(FIXED[1], kind="type", text="Test draft")
        invalid = [
            [typed, dict(VISUAL[0], goal="Locate TEST draft")],
            [dict(VISUAL[0], options=[dict(first, when="Test draft saved"), dict(second, action=typed)])],
            [dict(VISUAL[0], options=[first, dict(second, code="unused")])],
            [dict(VISUAL[0], goal="Unexpected\nline")],
            [dict(VISUAL[0], options=[first, first])],
        ]
        for i, steps in enumerate(invalid):
            await refused(run.c, run.app, "run_plan", app="Display", steps=steps, request_id=f"invalid-{i}")
    print("Saved preferences, private mode, injected fields and typed echoes blocked before any prefix or capture")


async def routing(exe):
    for case in ("vision", "external"):
        async with session(exe) as run:
            first = await run.ask(case, 2)
            wrong = dict(first, choice=2) if case == "vision" else dict(first, state="blocked")
            await run.send(dict(wrong, task="other"))
            await run.send(dict(wrong, id="other"))
            other = (dict(type="decision_result", state="blocked") if case == "vision"
                     else dict(type="vision_result", choice=1))
            await run.send(dict(other, id=first["id"], task=first["task"]))
            await run.send(first)
            if case == "vision":
                await run.steps(VISION[4:9])
                second = await run.take(VISION[9])
            else:
                await run.steps(STATUS[5:8])
                second = await run.take(STATUS[8])
            # A late answer for the first request would choose the wrong target or halt step two.
            await run.send(first if case == "vision" else wrong)
            await run.send(second)
            await run.steps(VISION[10:14] if case == "vision" else STATUS[9:10])
            report = await run.result(2)
            expected = [dict(kind="click", result="ok", local_status="ready", choice=i) for i in (1, 2)]
            if case == "external":
                expected = [dict(kind="click", result="ok", decision_status="ready")] * 2
            assert report["steps"] == expected
    print("Saved Decisions preset kept local, wrong and stale answers ignored, fresh reads before verification")


async def invalid_answers(exe):
    for case, bad in [
        ("vision", [dict(choice=x) for x in (0, True, 1.0, "1", 3, -1, None, [1])] +
         [dict(choice=1, allow=True), dict(choice=1, code="unused")]),
        ("external", [dict(state=x) for x in ("blocked", "unavailable", "continue", None, ["ready"])] +
         [dict(state="ready", allow=True)]),
    ]:
        for patch in bad:
            async with session(exe) as run:
                answer = await run.ask(case, 2)
                await run.send(answer | patch)
                report = await run.result()
                if case == "external" and patch["state"] == "blocked":
                    assert report["steps"][0]["decision_status"] == "blocked"
    print("Abstention, blocked, unavailable, malformed and extended replies never advanced a plan")


async def stability(exe):
    async with session(exe) as run:
        await run.start(VISUAL[:1])
        await run.take(VISION[0], [dict(type="text", text=tree(0).replace("Window 0", 'Window 0: "Different"'))])
        await run.steps(VISION[1:3])
        assert (await run.result())["reason"] == "vision_window_unavailable"
    for change in ("offscreen", "window", "image", "tree", "target", "document", "renumbered", "late"):
        async with session(exe) as run:
            await run.start(VISUAL[:1])
            await run.steps(VISION[:2])
            if change == "offscreen":
                await run.take(VISION[2], [dict(type="text", text=CAPTION.replace("true", "false")), FRAME[1]])
                await run.result()
                continue
            caption = dict(type="text", text=CAPTION.replace("300x200", "1x1"))
            await run.take(VISION[2], [caption, PICTURE] if change == "image" else FRAME)
            await run.send(await run.take(VISION[3]))
            if change == "image":
                await run.take(VISION[4], [caption, OTHER_PIXEL])
            elif change == "window":
                await run.take(VISION[4], [dict(type="text", text=CAPTION.replace("Example", "Other")), FRAME[1]])
            else:
                await run.take(VISION[4])
                fresh = tree(0)
                if change == "late":
                    await until(lambda: len(run.app.received) > run.count)
                    run.save(privateMode=True)
                elif change == "document":
                    fresh = fresh.replace("Window 0", 'Window 0: "Other"')
                elif change == "renumbered":
                    fresh = fresh.replace("5 text", "15 text")
                elif change == "target":
                    fresh = fresh.replace("1 button One", "1 button Other")
                else:
                    fresh = fresh.replace("text 0", "text changed")
                await run.take(step(READ, fresh))
            await run.result()
    print("Invisible window, changed pixels, title, tree, target or late permission change prevented input")


async def status_checks(exe):
    async with session(exe) as run:
        answer = await run.ask("external", 2)
        await run.send(answer)
        await run.take(step(READ, tree(1).replace("Window 0", "Window 1")))
        await run.result()
    async with session(exe) as run:
        answer = await run.ask("external")
        await run.send(dict(answer, state="loading"))
        await run.take(STATUS[5])
        await run.take(step(READ, tree(1).replace("Ready", "Saved")))
        report = await run.result(1)
        assert report["steps"][0]["decision_status"] == "loading"
    async with session(exe) as run:
        typed = dict(FIXED[0], kind="type", text="Test draft")
        await run.start([typed])
        await run.steps(STATUS[:2])
        await run.take(step('computer.app("Display").element(1).type_text("Test draft")', "ok", typed["title"]))
        await run.take(step(READ, tree(1).replace("Ready", "Saved test draft")))
        report = await run.result(1)
        assert "decision_status" not in report["steps"][0]
    print("Ready required a fresh window, loading polled without rebilling and typed labels stayed local")


async def policy_and_timeout(exe):
    for patch in (dict(privateMode=True), dict(mcpEnabled=False), dict(localDecisionModel=False)):
        async with session(exe) as run:
            run.save(**patch)
            await run.start(FIXED[:1])
            await run.steps(STATUS[:4])
            report = await run.result(1)
            assert report["steps"] == [dict(kind="click", result="ok")]
    async with session(exe) as run:
        first, second = VISUAL[0]["options"]
        selected = dict(first, action=dict(first["action"], risky=True))
        await run.start([dict(VISUAL[0], options=[selected, second])])
        await run.steps(VISION[:3])
        await run.send(await run.take(VISION[3]))
        await run.steps(VISION[4:6])
        expected, reply = VISION[6]
        await run.take((dict(expected, risky=True), reply))
        await run.steps(VISION[7:8])
        await run.result(1)
    for case in ("external", "vision"):
        async with session(exe) as run:
            answer = await run.ask(case, 2)
            report = await run.result(timeout=10)
            assert report["reason"] == ("decision_unavailable" if case == "external" else "vision_unavailable")
            await run.send(answer)
            assert await run.c.request("ping") == {}
    print("Private steps stayed local, the selected risk flag survived and expired replies could not run inputs")


async def interrupted(exe):
    for case in ("external", "vision"):
        for patch in (dict(privateMode=True), dict(decisionProvider="openai"), dict(decisionModel="alternate")):
            async with session(exe) as run:
                answer = await run.ask(case, 2)
                run.save(**patch)
                await run.send(answer)
                assert (await run.result())["reason"] == "decision_changed"
        for action in ("cancel", "stop", "pause", "disconnect"):
            async with session(exe) as run:
                answer = await run.ask(case, 2)
                if action == "cancel":
                    await run.c.send(method="notifications/cancelled", params=dict(requestId="plan"))
                    response = await run.c.read()
                    assert response["id"] == "plan" and response["error"]["message"] == "Request cancelled"
                    await run.send(answer)
                    await refused(run.c, run.app, "run_plan", app="Display", steps=FIXED[:1], request_id="batch")
                elif action == "stop":
                    await run.c.send(id="stop", method="tools/call", params=dict(name="stop", arguments={}))
                    await run.result()
                    response = await run.c.read()
                    assert response["id"] == "stop" and response["result"]["structuredContent"]["phase"] == "stopped"
                    assert run.app.received[run.count] == {"type": "stop"}
                    run.count += 1
                    await run.send(answer)
                elif action == "pause":
                    await run.app.emit("paused", reason="User input")
                    await run.app.emit("resumed")
                    await run.send(answer)
                    await run.result()
                else:
                    await run.app.drop_clients()
                    assert (await run.result())["phase"] == "lost"
                assert await run.c.request("ping") == {}
    print("Live setting changes, cancellation, stop, pause and link loss invalidated both checks without replay")


async def exercise(exe):
    BUILD.mkdir(exist_ok=True)
    for check in (preflight, routing, invalid_answers, stability, status_checks, interrupted, policy_and_timeout):
        await check(exe)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O")
    asyncio.run(asyncio.wait_for(exercise(Path(sys.argv[1]).resolve(strict=True)), 90))
