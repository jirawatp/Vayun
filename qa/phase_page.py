"""Asks the bar's own page when a question is on the screen, for qa/phase_bench.py.

The page answers over the DevTools port of its browser. The kit opens that port for a Demo it started itself, only on
this computer and only for the runs of one workload. The pages of a build need no change, so an original one can answer.
"""

import asyncio
import base64
from http.client import HTTPConnection, HTTPException
from itertools import count
import json
import os
from struct import pack, unpack

BROWSER = {"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "--remote-debugging-port=0"}  # 0: any free port.
# The bar asks in its confirm phase, with a button for yes and one for no. The words depend on the language of Windows.
# A question that is still there from before does not count. Two frames later the browser has drawn the new one.
ASKED = """new Promise(done => {
  let fresh = false, watch;
  const asks = () => [...document.querySelectorAll('[data-phase="confirm"] button')]
    .filter(button => button.getBoundingClientRect().width > 0).length > 1;
  const look = () => {
    if (!asks()) fresh = true;
    else if (fresh) {
      watch.disconnect();
      requestAnimationFrame(() => requestAnimationFrame(() => done(true)));
    }
  };
  watch = new MutationObserver(look);
  watch.observe(document.documentElement, { subtree: true, childList: true, attributes: true });
  look();
})"""


def _pages(port):
    """The browser's list of its pages. A plain connection, so that no proxy setting can send it anywhere else."""
    connection = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        connection.request("GET", "/json/list")
        return json.loads(connection.getresponse().read(2**20))
    finally:
        connection.close()


class Page:
    """A minimal client of one page: text messages both ways, no events, one address on this computer."""

    @classmethod
    async def open(cls, profile, view):
        """The page of this view, as soon as the browser of this profile has one."""
        while True:
            for found in profile.rglob("DevToolsActivePort"):
                try:
                    port = int(found.read_text(encoding="ascii").split()[0])
                    pages = await asyncio.to_thread(_pages, port)
                except (OSError, ValueError, IndexError, HTTPException):
                    continue
                for page in pages:
                    if f"view={view}" in page.get("url", "") and page.get("type") == "page":
                        return await cls()._connect(port, page["id"])
            await asyncio.sleep(0.05)

    async def _connect(self, port, page):
        self.reader, self.writer = await asyncio.open_connection("127.0.0.1", port, limit=2**20)
        key = base64.b64encode(os.urandom(16)).decode()
        self.writer.write((f"GET /devtools/page/{page} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n"
                           f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        if b" 101 " not in (await self.reader.readuntil(b"\r\n\r\n")).split(b"\r\n")[0]:
            raise ConnectionError("The page takes no connection")
        self.ids = count(1)
        return self

    def close(self):
        self.writer.close()

    async def _send(self, expression):
        number = next(self.ids)
        text = json.dumps(dict(id=number, method="Runtime.evaluate",
                               params=dict(expression=expression, awaitPromise=True, returnByValue=True))).encode()
        # A client has to mask what it sends. The mask hides nothing and may be zero.
        size = bytes([0x80 | len(text)]) if len(text) < 126 else pack(">BH", 0x80 | 126, len(text))
        self.writer.write(b"\x81" + size + bytes(4) + text)
        await self.writer.drain()
        return number

    async def _answer(self, number):
        while True:
            text, last = b"", False
            while not last:
                head, size = await self.reader.readexactly(2)
                if size > 125:
                    size, = unpack(*((">H", await self.reader.readexactly(2)) if size == 126 else
                                     (">Q", await self.reader.readexactly(8))))
                part = await self.reader.readexactly(size)
                if head & 15 > 2:  # Not text: a sign of life or the end.
                    if head & 15 == 8:
                        raise ConnectionError("The page closed the connection")
                    continue
                text, last = text + part, bool(head & 0x80)
            message = json.loads(text)
            if message.get("id") == number:
                return message["result"]["result"].get("value")

    async def watch(self):
        """Look out for the next question from now on. `asked` tells when it is there."""
        self.pending = await self._send(ASKED)
        await self._answer(await self._send("1"))  # The page works in order, so it is looking by now.

    async def asked(self):
        return await self._answer(self.pending)
