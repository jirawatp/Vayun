"""Stand-ins for programs the phase comparison starts: the desktop app with its bar, and the test window.

They speak the real protocols and draw a real picture, so the kit's own code runs unchanged. They measure nothing.
  desktop            as vayun.exe. VAYUN_FAKE=1 is Demo, otherwise it looks at the window.
  window SCREEN      as vayun-bench-window.exe. SCREEN is a file with what it shows, for the desktop to look at.
"""

import asyncio
import base64
import io
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "bridge"), str(ROOT / "qa")]
from tests.fake_app import FakeApp

import bench_window

HOME = Path(os.environ.get("VAYUN_HOME", "."))
ASK = "Capture vayun-bench-window and share the window image and text recognized locally from it with the MCP client?"


def picture(number, scale=1.0):
    """What the real window paints, cell by cell (qa/bench-window/main.rs)."""
    from PIL import Image, ImageDraw

    image = Image.new("RGB", (576, 429), "#f0f0f0")
    draw = ImageDraw.Draw(image)
    draw.rectangle((18, 43, 47, 86), fill=bench_window.GREEN)
    draw.rectangle((18 + 17 * 30, 43, 47 + 17 * 30, 86), fill=bench_window.RED)
    for at in range(16):
        white = number >> (15 - at) & 1
        for row in (0, 1):
            left, top = 48 + at * 30, 43 + row * 22
            draw.rectangle((left, top, left + 29, top + 21), fill="white" if white != row else "black")
    if scale != 1:
        image = image.resize((round(576 * scale), round(429 * scale)))
    data = io.BytesIO()
    image.save(data, "PNG")
    return data.getvalue()


class Bar:
    """The bar's page behind a DevTools port: HTTP for the list, one WebSocket for the page."""

    def __init__(self):
        self.shown = asyncio.Event()

    async def open(self):
        self.server = await asyncio.start_server(self._serve, "127.0.0.1", 0)
        profile = HOME / "webview/EBWebView"
        profile.mkdir(parents=True)
        port = self.server.sockets[0].getsockname()[1]
        (profile / "DevToolsActivePort").write_text(f"{port}\n/devtools/browser/x", encoding="ascii")

    async def _serve(self, reader, writer):
        request = (await reader.readuntil(b"\r\n\r\n")).decode()
        if request.startswith("GET /json/list "):
            pages = [dict(id=view, type="page", url=f"http://tauri.localhost/index.html?view={view}") for view in ("ink", "bar")]
            body = json.dumps(pages).encode()
            writer.write(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n%b" % (len(body), body))
            writer.close()
            return
        assert request.startswith("GET /devtools/page/bar ") and "Origin" not in request
        writer.write(b"HTTP/1.1 101 WebSocket Protocol Handshake\r\nUpgrade: websocket\r\n\r\n")
        waiting = set()
        try:
            while True:
                head, size = await reader.readexactly(2)
                size &= 127
                size = int.from_bytes(await reader.readexactly(2)) if size == 126 else size
                mask, text = await reader.readexactly(4), await reader.readexactly(size)
                assert head == 0x81
                message = json.loads(bytes(byte ^ mask[n % 4] for n, byte in enumerate(text)))
                answer = asyncio.create_task(self._evaluate(message, writer))
                waiting.add(answer)
        except asyncio.IncompleteReadError:
            for answer in waiting:
                answer.cancel()

    async def _evaluate(self, message, writer):
        if "data-phase" in message["params"]["expression"]:
            self.shown.clear()
            await self.shown.wait()
            value = True
        else:
            value = 1
        text = json.dumps(dict(id=message["id"], result=dict(result=dict(value=value, about="x" * 200)))).encode()
        # A sign of life first, and then the answer in two pieces, a short and a long one.
        writer.write(b"\x89\x00" + b"\x01\x05" + text[:5] + b"\x80\x7e" + (len(text) - 5).to_bytes(2) + text[5:])


class Desktop(FakeApp):
    """The side of the app that an MCP client sees, and a bar that asks when the client cannot."""

    bar, forms = None, {}

    async def _serve(self, reader, writer):
        # Steps take time here, so the messages after one have to be read meanwhile.
        self.tasks = set()
        lines = asyncio.StreamReader(limit=2**20)

        async def read():
            while line := await reader.readline():
                message = json.loads(line)
                if message.get("type") == "form_result":
                    self.forms[message["challenge"]].set_result(message["decision"] == "allow")
                    continue
                if message.get("type") == "stop":
                    for task in list(self.tasks):
                        task.cancel()
                lines.feed_data(line)
                if message.get("type") == "step":
                    await asyncio.sleep(0.01)  # Until the line above is known to belong to this client.
                    self.tasks.add(asyncio.create_task(self._step(message, writer)))
            lines.feed_eof()

        reading = asyncio.create_task(read())
        await super()._serve(lines, writer)
        reading.cancel()

    async def _allowed(self, message, question, writer):
        if call := message.get("form_call"):
            answer = self.forms[message["id"]] = asyncio.get_running_loop().create_future()
            await self._tell(writer, json.dumps(dict(type="ask_form", form_call=call, task=self.task, id=message["id"],
                                                     challenge=message["id"], question=question)))
            return await answer
        self.bar.shown.set()
        await asyncio.Event().wait()  # Nobody clicks the bar in a test.

    async def _step(self, message, writer):
        look = ".read(" in message["code"]
        demo = "VAYUN_FAKE" in os.environ
        if demo and look:
            await asyncio.sleep(0.2)
        elif not await self._allowed(message, ASK if look else "Allow this one action?", writer):
            await self.answer_step(message["id"], "not_run", note="Skipped")
            return
        content = [dict(type="text", text="A demo window")] if demo else self._look()
        await self.answer_step(message["id"], content=content)

    def _look(self):
        """The window as it is right now. A build that is wrong on purpose reads one of these files instead."""
        folder = HOME.parent
        shown = (folder / "screen").read_text(encoding="utf8")
        number = bench_window.now_ms() % bench_window.NUMBERS if shown == "clock" else int(shown)
        if (folder / "stale").exists():
            number = 12345
        names = bench_window.LABELS[:-1] if (folder / "blind").exists() else bench_window.LABELS
        return [dict(type="text", text="\n".join(f"button {name.upper()}" for name in names)),
                dict(type="image", mimeType="image/png", data=base64.b64encode(picture(number, 0.8)).decode())]


async def desktop():
    async with Desktop() as app:
        if "--remote-debugging-port=0" in os.environ.get("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", ""):
            app.bar = Bar()
            await app.bar.open()
        pending = HOME / "mcp.json.new"
        pending.write_text(json.dumps(dict(port=app.port, token=app.token)), encoding="utf8")
        pending.replace(HOME / "mcp.json")
        await asyncio.Event().wait()


def window(screen, *front):
    """In front from the start, or after as many questions as `front` says."""
    behind = int(front[0]) if front else 0
    print("behind" if behind else "front", flush=True)
    for line in sys.stdin:
        word, _, number = line.strip().partition(" ")
        if word == "front":
            behind = max(0, behind - 1)
        else:
            Path(screen).write_text(number or word, encoding="utf8")
        print("behind" if behind else "front", flush=True)


if __name__ == "__main__":
    asyncio.run(desktop()) if sys.argv[1] == "desktop" else window(*sys.argv[2:])
