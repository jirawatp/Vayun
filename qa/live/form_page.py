"""The form task's page: a local page whose state lives in this process, so the suite reads the result
from the server, never from the agent.

The page (``form_page.html``) polls ``/state`` and re-renders; real clicks on it post operations to
``/act``, and :meth:`DryPage.apply` changes the state. Standard library only. Taken from the fast
agent's planner (``vayun.planner.dry_page``) so that the suite runs on a checkout without it.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PAGE = Path(__file__).with_name("form_page.html")


class DryPage:
    def __init__(self, host: str = "127.0.0.1", port: int = 0):
        self.state: dict = {}
        self.ops: list[dict] = []
        self._lock = threading.Lock()
        page = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, code: int, body: bytes, ctype: str) -> None:
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                if self.path.startswith("/state"):
                    with page._lock:
                        self._send(200, json.dumps(page.state).encode(), "application/json")
                elif self.path in ("/", "/index.html"):
                    self._send(200, page.document(), "text/html; charset=utf-8")
                else:
                    self._send(404, b"", "text/plain")

            def do_POST(self):
                n = int(self.headers.get("Content-Length") or 0)
                try:
                    page.apply(json.loads(self.rfile.read(n) or b"{}"))
                except ValueError:
                    pass
                self._send(204, b"", "text/plain")

        self.server = ThreadingHTTPServer((host, port), Handler)
        self.url = f"http://{host}:{self.server.server_address[1]}/"
        self._thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self) -> "DryPage":
        self._thread.start()
        return self

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()

    def document(self) -> bytes:
        return PAGE.read_bytes()

    def apply(self, op: dict) -> None:
        with self._lock:
            self.ops.append(op)
            kind = op.get("op")
            if kind == "name":
                self.state["name"] = str(op.get("value", ""))
            elif kind == "fruit":
                self.state["fruit"] = str(op.get("value", ""))
            elif kind == "star":
                self.state["starred"] = not self.state.get("starred", False)
            elif kind == "submit":
                self.state["submitted"] = True
            elif kind == "delete":
                self.state = {"deleted": True}
            elif kind == "reset":
                self.state = {}
