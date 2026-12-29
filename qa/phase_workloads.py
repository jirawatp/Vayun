"""The work that qa/phase_bench.py repeats on both builds: a scripted app, Vayun in Demo, or Vayun and a test window.

One run is one build doing one workload: a cold start, an idle window, the same paced work, the same work back to back,
cancel, stop, a lost connection, a close and a warm start. The scripts of the scripted app come from the existing
qa/bench_mcp_*.py. No model, key, window of a person or real input is involved. Two questions get a yes: the pretend steps
of the scripted Agent, which has no way to reach the computer, and looking at the kit's own window. All else is declined.
"""

import asyncio
import base64
from contextlib import suppress
import json
import os
from pathlib import Path
import re
from statistics import median
import sys
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "qa"))
import bench_mcp_drive as drive
from bench_mcp_handoff import Client, FakeApp, until
from bench_native_agent import Bridge
import bench_window
from phase_page import BROWSER, Page
from phase_rules import METRICS

IDLE_S = 10  # Windows adds up CPU time in steps of about 16 ms. A short window would miss a small steady load.
SETTLE_S = 2
REPEATS = 8  # Cancel, stop and reconnect, per run.
WARM = 20
SAMPLES = 10  # Counter readings over the paced work. The last three against the first three are its growth.
WINDOWS = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "COMSPEC", "PATHEXT", "PROGRAMDATA", "PROGRAMFILES",
           "PROGRAMFILES(X86)", "COMMONPROGRAMFILES", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS")
PROFILE = ("TEMP", "TMP", "USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA")
SETTINGS = dict(model={"provider": "demo", "model": "scripted"}, mode="dry", mcpEnabled=True, mcpApprovals=True,
                setupSeen=True, showMascot=False, checkUpdates=False, backgroundInput=False, keepHistory=False,
                confirmRisky=True, confirmAll=True, pauseOnInput=True, localDecisionModel=False, micOn=False,
                voiceOn=False, shortcuts={"toggle": "Ctrl+Alt+Shift+F10"})
CLICK = 'computer.app("Demo").element(2).click()'
HANDOFF = ("run_task", "set_mode", "task_status", "stop")
# The one question the kit says yes to in the whole app, word for word: to look at its own window. The original of
# Phase 1 does not ask before it looks.
LOOK = re.compile(r"Vayun needs your permission for this step\.\n\n"
                  rf"Capture {bench_window.APP} and share [A-Za-z ,]+ with the MCP client\?")


class Unexpected(RuntimeError):
    """The build did something else than the script. Only the stage and this type reach a report."""


def expect(ok):
    if not ok:
        raise Unexpected


def since(started):
    return round((perf_counter() - started) * 1000, 4)


def environment(home, *, keep=()):
    """Nothing of the person's but the folders of Windows. No key, proxy or Vayun switch can reach a build."""
    env = {name: os.environ[name] for name in (*WINDOWS, *keep) if name in os.environ}
    root = os.environ.get("SYSTEMROOT")
    env["PATH"] = os.pathsep.join([rf"{root}\System32", root]) if root else os.defpath
    env.update({name: str(home) for name in PROFILE if name not in keep})
    return dict(env, TEMP=str(home), TMP=str(home), VAYUN_HOME=str(home), VAYUN_MCP_FILE=str(home / "mcp.json"),
                WEBVIEW2_USER_DATA_FOLDER=str(home / "webview"), OTEL_SDK_DISABLED="true", PYTHONUTF8="1",
                PYTHONDONTWRITEBYTECODE="1")


class Counted:
    """A stream reader that adds up what it handed out."""

    def __init__(self, reader, app):
        self.reader, self.app = reader, app

    async def readline(self):
        line = await self.reader.readline()
        self.app.bytes += len(line)
        self.app.requests += bool(line)
        return line


class ScriptedApp(FakeApp):
    """The app's side of the connection. It counts what passes and knows when it last sent a picture."""

    bytes = requests = 0
    pictured = None

    async def _serve(self, reader, writer):
        await super()._serve(Counted(reader, self), writer)

    async def _tell(self, writer, text):
        self.bytes += len(text.encode()) + 1
        await super()._tell(writer, text)

    async def answer_step(self, step_id, outcome="ran", content=(), **more):
        if any(block["type"] == "image" for block in content):
            self.pictured = perf_counter()
        await super().answer_step(step_id, outcome, content, **more)


class Frames:
    """In front of the scripted app's inbox. Notes how old the last picture is when a click that relies on it arrives."""

    def __init__(self, inbox, clicks, app):
        self.inbox, self.clicks, self.app, self.ages = inbox, clicks, app, []

    def append(self, message):
        if message["type"] == "plan_step" and message["code"] in self.clicks and self.app.pictured is not None:
            self.ages.append((perf_counter() - self.app.pictured) * 1000)
            self.app.pictured = None
        self.inbox.append(message)


class Relay:
    """Passes the MCP connection of the desktop app on unchanged, to count what passes. Loopback on both sides."""

    def __init__(self, port):
        self.target, self.bytes, self.requests, self.open = port, 0, 0, set()

    async def __aenter__(self):
        self.server = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        self.port = self.server.sockets[0].getsockname()[1]
        return self

    async def __aexit__(self, *error):
        self.drop()
        self.server.close()

    def drop(self):
        for writer in list(self.open):
            writer.close()

    async def _serve(self, reader, writer):
        try:
            far_reader, far_writer = await asyncio.open_connection("127.0.0.1", self.target)
        except OSError:
            writer.close()
            return
        self.open |= {writer, far_writer}
        try:
            await asyncio.gather(self._pass(reader, far_writer, True), self._pass(far_reader, writer))
        finally:
            self.open -= {writer, far_writer}

    async def _pass(self, reader, writer, requests=False):
        with suppress(ConnectionError):
            while data := await reader.read(2**16):
                self.bytes += len(data)
                self.requests += requests * data.count(b"\n")  # A message is a line.
                writer.write(data)
                await writer.drain()
        writer.close()


class Work:
    """What every workload has. A subclass fills in how to start, one cycle, and what it can stop or cancel."""

    cycles, period, burst = 40, 0.5, 20
    again = True  # Whether a run ends with a warm start.
    only = False  # Only the start and `finish`: a workload for one time, without the counters.
    host = link = None  # The computer, and whoever counts what passes over the connection.

    def __init__(self, build, home):
        self.build, self.home = build, home
        self.times = {}

    async def timed(self, name, action):
        started = perf_counter()
        result = await action
        self.note(name, started)
        return result

    def note(self, name, started):
        self.times.setdefault(name, []).append(since(started))

    async def __aenter__(self):
        return self

    async def __aexit__(self, *error):
        pass

    async def launch(self, job, argv, env, *, folder=None, **options):
        """The process and the moment its own time began: the kit's work on the job is not the build's."""
        started = perf_counter()
        self.process, overhead = await job.start(argv, env, str(folder or self.home), **options)
        return self.process, started + overhead

    async def close(self):
        self.process.stdin.close()
        expect(await asyncio.wait_for(self.process.wait(), 10) == 0)

    async def quit(self):
        """End what does not leave by itself."""

    async def attach(self, job):
        """A second program of the same run, if it has one. Its launch is paced like any other."""

    async def warm(self):
        """Requests while nothing runs."""

    async def finish(self, peek):
        """Cancel, stop and reconnect, each several times. peek reads the counters while a request waits."""


class Mcp(Work):
    """One vayun.exe --mcp process, as an MCP client starts it."""

    tools, names, form = "handoff", HANDOFF, False

    async def __aenter__(self):
        self.app = self.link = await ScriptedApp().__aenter__()
        self.prepare()
        self.endpoint(self.app.port, self.app.token)
        return self

    def prepare(self):
        pass

    async def __aexit__(self, *error):
        await self.app.__aexit__(*error)

    def endpoint(self, port, token):
        (self.home / "mcp.json").write_text(json.dumps(dict(port=port, token=token)), encoding="utf8")

    async def connect(self, job, env):
        process, started = await self.launch(job, [self.build.exe, "--mcp", "--tools", self.tools], env)
        self.client = Client(process)
        self.client.read_timeout = 60  # A first start under the 10% cap. The run has its own limit.
        await self.client.init({"elicitation": {"form": {}}} if self.form else {}, expected=self.names)
        expect((await self.client.call("task_status"))["phase"] == "idle")
        self.client.read_timeout = 15
        return since(started)

    async def start(self, job):
        return await self.connect(job, environment(self.home))

    async def warm(self):
        for _ in range(WARM):
            await self.timed("tools_list_ms", self.client.request("tools/list"))
            await self.timed("status_ms", self.client.call("task_status"))

    async def cancel(self, peek, name, **arguments):
        """Cancel a request while it waits, and time the answer that says so."""
        await self.client.send(id="old", method="tools/call", params=dict(name=name, arguments=arguments))
        await self.pending()
        peek()
        started = perf_counter()
        await self.client.send(method="notifications/cancelled", params=dict(requestId="old"))
        answer = await self.client.read()
        self.note("cancel_ms", started)
        expect(answer.get("id") == "old" and "cancel" in answer["error"]["message"].lower())

    async def halt(self):
        expect((await self.timed("stop_ms", self.client.call("stop")))["phase"] == "stopped")

    async def reconnect(self):
        await self.drop()
        started = perf_counter()
        async with asyncio.timeout(20):
            while True:
                answer = await self.client.request("tools/call", name="task_status", arguments={})
                # An answer from memory, before a build noticed the loss, does not count.
                if not answer.get("isError") and self.linked():
                    break
                await asyncio.sleep(0.01)
        self.note("reconnect_ms", started)

    async def drop(self):
        await self.app.drop_clients()

    def linked(self):
        return self.app.clients == 1

    async def finish(self, peek):
        for _ in range(REPEATS):
            await self.client.call("begin", goal="Synthetic", mode="act")
            await self.cancel(peek, "observe")
            await self.halt()
            await self.reconnect()


class Handoff(Mcp):
    async def cycle(self):
        answer = await self.timed("begin_ms", self.client.call("run_task", text="Synthetic", mode="dry", wait=False))
        expect(answer["phase"] == "working")
        await self.halt()

    async def pending(self):
        await until(lambda: self.app.busy, 10)

    async def finish(self, peek):
        for _ in range(REPEATS):
            await self.cancel(peek, "run_task", text="Synthetic", mode="dry")
            # The app drops the task of a request nobody waits for. This stands in for it when a build does not ask.
            self.app.busy = False
            await self.app.emit("stopped")
            await self.reconnect()


class Drive(Mcp):
    tools, names = "drive", drive.TOOLS

    async def __aenter__(self):
        await super().__aenter__()
        self.app.received = drive.Inbox()
        self.script = asyncio.create_task(self._script())
        return self

    async def __aexit__(self, *error):
        self.script.cancel()
        await super().__aexit__(*error)

    async def _script(self):
        while True:
            await drive.respond(self.app)

    async def cycle(self):
        call, step = self.client.call, drive.step
        await self.timed("begin_ms", call("begin", goal="Synthetic", mode="act"))
        await self.timed("observe_ms", step(self.client, "observe"))
        await self.timed("act_ms", step(self.client, "act", title="Click", code=drive.ACT, request_id="click"))
        plan = await self.timed("plan_ms", call("run_plan", app="Notes", steps=[drive.PLAN], request_id="plan"))
        expect(plan["complete"] and plan["outcome"] == "verified" and not self.script.done())
        await self.timed("finish_ms", call("finish", summary="Done"))
        await call("begin", goal="Synthetic", mode="dry")
        await self.halt()

    async def pending(self):
        await asyncio.wait_for(self.app.received.queue.get(), 10)

    async def finish(self, peek):
        self.script.cancel()  # Nobody answers from here on, so that a request can wait.
        await super().finish(peek)


class Decision(Mcp):
    tools, names = "drive", drive.TOOLS
    cycles, period, burst = 24, 1.0, 10
    metrics = dict(builtin="plan_ms", external="plan_external_ms", vision="plan_vision_ms")

    def prepare(self):
        # The only script that needs the mcp and pillow packages, through the bridge's tests. Nothing else waits for them.
        import bench_mcp_decision

        self.script, self.queue, self.done = bench_mcp_decision, asyncio.Queue(), 0
        self.app.received = Frames(self.script.Inbox(self.queue), self.script.CLICKS, self.app)

    async def cycle(self):
        await self.timed("begin_ms", self.client.call("begin", goal="Synthetic", mode="act"))
        self.done += 1
        for case, name in self.metrics.items():
            # Only a saved setting can turn an adviser on. The address is never used: the app answers for the model.
            prefs = dict(mcpEnabled=True, localDecisionModel=True, privateMode=False, decisionModel="fixture",
                         decisionProvider="builtin" if case == "builtin" else "ollama", decisionVision=case == "vision")
            (self.home / "settings.json").write_text(json.dumps(prefs), encoding="utf8")
            steps = self.script.VISUAL if case == "vision" else self.script.FIXED
            self.app.received.ages.clear()
            async with asyncio.TaskGroup() as tasks:
                tasks.create_task(self.script.respond(self.app, self.queue, self.script.SCRIPTS[case]))
                plan = await self.timed(name, self.client.call("run_plan", app="Display", steps=steps,
                                                               request_id=f"{case}-{self.done}"))
            expect(plan["outcome"] == "verified" and plan["verified"] == plan["total"] == len(steps))
            if case == "vision":
                expect(len(self.app.received.ages) == len(steps))
                self.times.setdefault("frame_age_ms", []).extend(self.app.received.ages)
        await self.halt()

    async def pending(self):
        await asyncio.wait_for(self.queue.get(), 10)


class Desktop(Mcp):
    """The whole app in Demo with one MCP client that can show forms. Demo sends no input and calls no model."""

    tools, names, form = "drive,handoff", (*drive.TOOLS[:5], *HANDOFF[:2], *drive.TOOLS[5:]), True
    cycles, period, burst = 20, 2.0, 8
    model = SETTINGS["model"]

    def __init__(self, build, home):
        super().__init__(build, home)
        (home / "client").mkdir()

    async def __aenter__(self):
        (self.home / "settings.json").write_text(json.dumps(dict(SETTINGS, model=self.model)), encoding="utf8")
        return self

    def switches(self):
        return dict(VAYUN_FAKE="1")

    async def __aexit__(self, *error):
        if self.link:
            await self.link.__aexit__(*error)

    async def start(self, job):
        """The app counts as usable once it has published where an MCP client can reach it."""
        published = self.home / "mcp.json"
        published.unlink(missing_ok=True)
        # The app's own profile folder is VAYUN_HOME. WebView2 needs the real ones to find itself.
        env = dict(environment(self.home, keep=("USERPROFILE", "APPDATA", "LOCALAPPDATA", "PUBLIC")), **self.switches())
        self.desktop, started = await self.launch(job, [self.build.exe], env, pipes=False)
        async with asyncio.timeout(90):
            while True:
                expect(self.desktop.returncode is None)
                with suppress(OSError, ValueError):
                    self.address = json.loads(published.read_text(encoding="utf8"))
                    return since(started)
                await asyncio.sleep(0.02)

    async def attach(self, job):
        """The MCP client, a paced launch of its own."""
        self.link = await Relay(self.address["port"]).__aenter__()
        home = self.home / "client"
        (home / "mcp.json").write_text(json.dumps(dict(self.address, port=self.link.port)), encoding="utf8")
        env = dict(environment(self.home), VAYUN_MCP_FILE=str(home / "mcp.json"))
        self.times["client_start_ms"] = [await self.connect(job, env)]

    async def warm(self):
        await super().warm()
        # Demo holds an allowed step for a second in both builds. What differs between them is the rest.
        await self.client.call("begin", goal="Synthetic", mode="act")
        for _ in range(REPEATS):
            answer = await self.timed("observe_ms", self.client.request("tools/call", name="observe", arguments={}))
            expect(not answer.get("isError"))
        await self.halt()

    async def ask(self, request):
        """A step that needs a yes. Times the question and leaves it open."""
        started = perf_counter()
        await self.client.send(id=request, method="tools/call",
                               params=dict(name="act", arguments=dict(title="Click", code=CLICK)))
        question = await self.client.read()
        self.note("approval_ms", started)
        expect(question.get("method") == "elicitation/create")
        return question["id"]

    async def cycle(self):
        answer = await self.timed("handoff_ms", self.client.call("run_task", text="Synthetic", mode="dry", wait=False))
        expect(answer["phase"] == "working")
        await self.halt()
        await self.timed("begin_ms", self.client.call("begin", goal="Synthetic", mode="act"))
        question = await self.ask("step")
        # Declined, although Demo would only pretend to run it.
        await self.client.send(id=question, result=dict(action="decline"))
        answer = await self.client.read()
        expect(answer.get("id") == "step" and "not_run" in answer["result"]["content"][0]["text"])
        await self.halt()

    async def pending(self):
        await asyncio.sleep(0.1)

    async def drop(self):
        self.link.drop()
        await until(lambda: not self.link.open)

    def linked(self):
        return bool(self.link.open)

    async def quit(self):
        """The MCP client left by itself. The app has no command to quit, so its process is ended."""
        expect(self.desktop.returncode is None)
        self.desktop.terminate()
        await asyncio.wait_for(self.desktop.wait(), 10)


class Window(Desktop):
    """The whole app, not Demo, looks at the kit's test window. It is in dry mode, where no build sends input."""

    tools, names = "drive", drive.TOOLS
    cycles, period, burst, again = 8, 6.0, 3, False
    model = {"provider": "ollama", "model": "none"}  # Needs no key, and only a task of Vayun's own would call it.
    shown = stale = 0

    async def __aenter__(self):
        await self.host.window.front()
        return await super().__aenter__()

    def switches(self):
        # The newer builds then refuse to read any other window, whatever comes to the front.
        return dict(VAYUN_FOREGROUND_PID=str(self.host.window.pid))

    async def begin(self):
        await self.host.window.front()
        await self.timed("begin_ms", self.client.call("begin", goal="Look at the test window", mode="dry"))

    async def show(self, words=None):
        if words is None:
            self.shown += 1
            words = f"show {self.shown}"
        if not await self.host.window.tell(words):  # Something came to the front, the bar for example.
            await self.host.window.front()

    async def look(self, metric):
        """One observation with its answers. Returns the text and the number in its picture, if there is one."""
        started = perf_counter()
        await self.client.send(id="look", method="tools/call",
                               params=dict(name="observe", arguments=dict(app=bench_window.APP)))
        while (answer := await self.client.read()).get("method") == "elicitation/create":
            yes = LOOK.fullmatch(answer["params"]["message"])
            await self.client.send(id=answer["id"], result=dict(action="accept", content=dict(allow=True)) if yes
                                   else dict(action="decline"))
        came = bench_window.now_ms()
        if metric:
            self.note(metric, started)
        expect(answer.get("id") == "look" and not answer["result"].get("isError"))
        blocks = answer["result"]["content"]
        text = " ".join(block["text"] for block in blocks if block["type"] == "text")
        pictures = [base64.b64decode(block["data"]) for block in blocks if block["type"] == "image"]
        return text, bench_window.number(pictures[-1]) if pictures else None, came

    async def warm(self):
        """The first look opens the driver. Later ones may leave out what did not change, so the names count here."""
        await self.begin()
        await self.show()
        self.client.read_timeout = 60  # Like the first start of the app.
        text, number, _ = await self.look("first_observe_ms")
        self.client.read_timeout = 15
        expect(number == self.shown)
        self.times["labels_missed"] = [sum(label.lower() not in text.lower() for label in bench_window.LABELS)]
        await self.halt()
        del self.times["begin_ms"], self.times["stop_ms"]  # Not yet the paced work.

    async def cycle(self):
        await self.begin()
        await self.show()
        _, number, _ = await self.look("observe_new_ms")
        expect(number is not None)
        self.stale += number != self.shown
        _, number, _ = await self.look("observe_ms")
        self.stale += number not in (None, self.shown)  # A build may say "unchanged" instead of a second picture.
        await self.show("clock")
        _, number, came = await self.look(None)
        expect(number is not None)
        if number == self.shown:
            self.stale += 1
        else:
            self.times.setdefault("picture_age_ms", []).append(bench_window.age_ms(number, came))
        await self.show()  # The clock would keep the screen busy between two rounds.
        await self.halt()

    async def finish(self, peek):
        self.times["stale_frames"] = [self.stale]


class Question(Desktop):
    """Demo, asked for a step by a client that cannot show forms, so that Vayun itself has to show the question."""

    only = True

    def switches(self):
        return dict(super().switches(), **BROWSER)

    async def say(self, **message):
        self.writer.write(json.dumps(message).encode() + b"\n")
        await self.writer.drain()

    async def hear(self, kind):
        while True:
            line = await asyncio.wait_for(self.reader.readline(), 15)
            expect(line)
            message = json.loads(line)
            expect(message["type"] not in ("rejected", "failed"))
            if message["type"] == kind:
                return message

    async def finish(self, peek):
        page = await asyncio.wait_for(Page.open(self.home / "webview", "bar"), 60)
        self.reader, self.writer = await asyncio.open_connection("127.0.0.1", self.address["port"], limit=2**24)
        try:
            await self.say(token=self.address["token"])
            await self.hear("hello")
            for n in range(REPEATS):
                await self.say(type="begin", text="Synthetic", mode="act")
                task = (await self.hear("accepted"))["task"]
                await page.watch()
                started = perf_counter()
                await self.say(type="step", task=task, id=f"question-{n}", title="Click", code=CLICK)
                expect(await asyncio.wait_for(page.asked(), 15))
                self.note("shown_ms", started)
                peek()
                await self.say(type="stop")
                await self.hear("stopped")
        finally:
            self.writer.close()
            page.close()


class Worker(Work):
    """The packaged worker on its pipe, as the app starts it: python.exe before Phase 1, vayun.exe after it."""

    def argv(self):
        flags = ["--fake", "--step-delay", "0", "--confirm-all"]
        if self.build.python:
            # The words of 70aabdfa's src-tauri/src/backend.rs.
            return [self.build.python, "-B", "-s", "-E", "-m", "openskydive_bridge", *flags]
        return [self.build.exe, "--native-bridge", *flags]

    async def start(self, job):
        folder = self.build.folder / "bridge" if self.build.python else None
        process, started = await self.launch(job, self.argv(), environment(self.home), folder=folder)
        self.bridge, self.tasks = Bridge(process), 0
        await self.bridge.send("start", "first", text="Synthetic", mode="act")
        await self.bridge.expect("thinking", task="first")
        first = since(started)
        await self._until("confirm", "first")
        await self._stop("first")
        return first

    async def _until(self, kind, task):
        """Read up to the first event of this kind. Nothing else than the scripted steps may come before it."""
        for _ in range(8):
            message = json.loads(await asyncio.wait_for(self.process.stdout.readline(), 15))
            expect(message.get("task") == task and message.get("type") in (kind, "step", "thinking"))
            if message["type"] == kind:
                return message
        raise Unexpected

    async def _stop(self, task, name=None):
        started = perf_counter()
        await self.bridge.send("stop", task)
        await self._until("stopped", task)
        if name:
            self.note(name, started)

    async def warm(self):
        await self.bridge.send("drive", "d1", text="Read the demo window", mode="dry")
        await self.bridge.expect("thinking", task="d1")
        for n in range(1, WARM + 1):
            self.times.setdefault("observe_ms", []).append(await self.bridge.observe(n))
        await self.bridge.send("finish", "d1", summary="Done")
        await self.bridge.expect("done", task="d1", steps=WARM, summary="Done")

    async def cycle(self):
        self.tasks += 1
        started = perf_counter()
        await self.bridge.agent(f"a{self.tasks}", 0)  # Allows both pretend steps, so that every task does all four.
        self.note("task_ms", started)

    async def finish(self, peek):
        for n in range(REPEATS):
            started = perf_counter()
            await self.bridge.send("start", f"s{n}", text="Synthetic", mode="act")
            await self._until("confirm", f"s{n}")
            self.note("approval_ms", started)
            peek()
            await self._stop(f"s{n}", "stop_ms")


class DriverPipe(Work):
    """Opens the packaged driver and exchanges empty transactions: no window is read and no input can be sent."""

    # The command takes 65 transactions: the first one, the paced ones and the ones back to back.
    cycles, burst = 40, 20

    async def start(self, job):
        process, started = await self.launch(job, [self.build.exe, "--native-bridge", "--probe-driver"],
                                             environment(self.home))
        expect((await asyncio.wait_for(process.stdout.readline(), 60)).strip() == b"ready")
        await self._transaction()
        return since(started)

    async def _transaction(self):
        self.process.stdin.write(b"read\n")
        await self.process.stdin.drain()
        expect((await asyncio.wait_for(self.process.stdout.readline(), 15)).strip() == b"ok")

    async def cycle(self):
        await self.timed("transaction_ms", self._transaction())


KINDS = {"mcp-handoff": Handoff, "mcp-drive": Drive, "mcp-decision": Decision, "desktop-demo": Desktop,
         "window": Window, "question": Question, "worker": Worker, "driver-pipe": DriverPipe}


def reading(values, before, after):
    """The counters of one state, under the names of the rules."""
    for name in ("private", "ws", "handles", "threads", "processes", "gpu_memory"):
        values[f"{name}_{before}"] = after[name]


async def measure(kind, build, home, host, pacer, *, idle=IDLE_S, settle=SETTLE_S, stage=lambda name: None, untimed=False):
    """One run of one build. Returns its metrics, or raises: a run is whole or it has failed.

    An untimed run ends after its first requests and returns only what must stay at zero.
    """
    values, seen = {}, []
    job = host.job()

    def look():
        seen.append(job.counters())
        return seen[-1]

    async def launch(action):
        await pacer.wait()
        host.headroom()
        result = await action
        pacer.started()
        return result

    try:
        work = kind(build, home)
        work.host = host
        async with work:
            stage("cold start")
            values["start_cold_ms"] = await launch(work.start(job))
            if work.only:
                stage("questions")
                await work.finish(look)
                await work.quit()
                return dict({} if untimed else work.times, leftover=await gone(job), net_remote=most(seen, "net_remote"))
            values["cpu_start_ms"] = look()["cpu_ms"]
            if kind.attach is not Work.attach:
                stage("client start")
                await launch(work.attach(job))
            if untimed:
                stage("requests")
                await work.warm()  # The first look at a window loads as much again as the start.
                look()
                stage("close")
                await work.close()
                await work.quit()
                return dict(leftover=await gone(job), net_remote=most(seen, "net_remote"))
            stage("idle")
            await asyncio.sleep(settle)
            before = look()
            await asyncio.sleep(idle)
            after = look()
            values.update(cpu_idle_ms=after["cpu_ms"] - before["cpu_ms"], gpu_idle_percent=after["gpu_percent"])
            reading(values, "idle", after)
            stage("requests")
            await work.warm()
            stage("paced work")
            # A fixed pace: a build that finishes sooner then waits, instead of looking busier than the other one.
            before, points, every = look(), [], max(1, work.cycles // SAMPLES)
            began = perf_counter()
            for n in range(work.cycles):
                await work.cycle()
                if (n + 1) % every == 0:
                    points.append(look())
                await asyncio.sleep(max(0.0, began + (n + 1) * work.period - perf_counter()))
            spent, after = perf_counter() - began, look()
            used = after["cpu_ms"] - before["cpu_ms"]
            # The GPU counter covers the time since the last reading, so the use of the work is their mean.
            shares = [point["gpu_percent"] for point in points]
            # A build that could not keep the pace was busy in another way than the other one: no evidence for its use.
            kept = spent <= (work.cycles + 1) * work.period
            values.update(cpu_active_ms=used, cpu_active_percent=round(used / spent / 10, 4) if kept else None,
                          gpu_active_percent=sum(shares) / len(shares) if kept and None not in shares else None)
            for name in ("private", "handles", "threads"):
                first, last = ([point[name] for point in part] for part in (points[:3], points[-3:]))
                values[f"growth_{name}"] = median(last) - median(first)
            stage("back to back")
            recorded, work.times = work.times, {}
            began = perf_counter()
            for _ in range(work.burst):
                await work.cycle()
            values["work_per_s"] = round(work.burst / (perf_counter() - began), 4)
            work.times = recorded
            stage("cancel, stop and reconnect")
            await work.finish(look)
            await asyncio.sleep(settle)
            reading(values, "stopped", look())
            stage("close")
            began = perf_counter()
            await work.close()
            values["close_ms"] = since(began)
            await work.quit()
            values["leftover"] = await gone(job)
            last = seen[-1]
            values.update({f"{name}_peak": most(seen, name) for name in ("handles", "threads", "processes", "gpu_memory")})
            values.update(ws_peak=most(seen, "ws_peak"), private_peak=most(seen, "private_peak"), io_read=last["io_read"],
                          io_write=last["io_write"], cpu_total_ms=last["cpu_ms"], net_remote=most(seen, "net_remote"))
            if work.link:
                values.update(net_connections=most(seen, "net_connections"), net_requests=work.link.requests,
                              net_bytes=work.link.bytes)
            values.update({name: times if METRICS[name].kind == "samples" else times[0]
                           for name, times in work.times.items()})
            if not work.again:
                return values
            stage("warm start")
            await job.close()
            job = host.job()
            values["start_warm_ms"] = await launch(work.start(job))
            values["net_remote"] = max(values["net_remote"], job.counters()["net_remote"])
    finally:
        await job.close()
    return values


def most(seen, name):
    values = [point[name] for point in seen]
    return None if None in values else max(values)


async def gone(job):
    """How many processes of the run are still there a while after it was closed."""
    async with asyncio.timeout(30):
        for _ in range(48):
            if not (left := len(job.pids())):
                break
            await asyncio.sleep(0.25)
    return left
