"""Loopback only. Run with the bridge dev environment."""
import base64
import http.client
import io
import json
import os
import tempfile
import threading
import unittest
from contextlib import contextmanager, nullcontext
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from unittest.mock import patch

from PIL import Image

import model_proxy
import demo_platform
import run_cassettes
import run_demo
from types import SimpleNamespace
from cassette import browser_id, clean_reply, Tape, fingerprint, replay_handler, RERECORD

REQ = dict(model="fixture", messages=[dict(role="system", content="synthetic prompt")],
           tools=[dict(function=dict(description="choose a fruit", parameters={"type": "object"}))])


@contextmanager
def serve(handler):
    with model_proxy.S(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever, args=(0.01,))
        thread.start()
        try:
            yield f"127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            thread.join()


def post(addr, req):
    conn = http.client.HTTPConnection(addr, timeout=3)
    try:
        conn.request("POST", "/api/v1/chat/completions", json.dumps(req))
        res = conn.getresponse()
        return res.status, res.getheader("Content-Type"), res.read()
    finally:
        conn.close()


class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        stream = json.loads(self.rfile.read(int(self.headers["Content-Length"]))).get("stream")
        data = b'{"model":"fixture","choices":[]}'
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream" if stream else "application/json")
        self.end_headers()
        self.wfile.write(b"data: " + data + b"\n\ndata: [DONE]\n\n" if stream else data)


class Tests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "calc.jsonl"

    def test_roundtrip(self):
        requests = [REQ, dict(REQ, stream=True)]
        tape = Tape(self.path, record=True)
        with serve(Upstream) as target, patch.dict(os.environ, DEMO_PROXY_TEST_UPSTREAM=target), \
                patch.object(model_proxy, "TEST_UPSTREAM", os.environ["DEMO_PROXY_TEST_UPSTREAM"]), \
                serve(model_proxy.handler("fixture", None, self.path.with_suffix(".log"), tape=tape)) as proxy:
            expected = [post(proxy, req) for req in requests]
        tape.finish()
        self.assertNotIn("synthetic prompt", self.path.read_text())
        self.assertIn(b"data: [DONE]", expected[1][2])
        tape = Tape(self.path)
        with serve(replay_handler(tape)) as proxy:
            cleaned = [(code, ct, clean_reply(body.decode(), "event-stream" in ct).encode())
                       for code, ct, body in expected]
            self.assertEqual([post(proxy, req) for req in requests], cleaned)
            tape.finish()
            self.assertEqual(post(proxy, REQ)[0], 400)
            with self.assertRaisesRegex(ValueError, RERECORD):
                tape.finish()

    def test_changed_or_missing_requests(self):
        tape = Tape(self.path, record=True)
        tape.capture(REQ, b"{}", "application/json")
        tape.finish()
        tape = Tape(self.path)
        with self.assertRaisesRegex(ValueError, RERECORD):
            tape.finish()
        with serve(replay_handler(tape)) as proxy:
            status, _, body = post(proxy, dict(REQ, tools=[]))
            self.assertEqual(status, 400)
            self.assertIn(RERECORD, json.loads(body)["error"]["message"])
            self.assertEqual(post(proxy, REQ)[0], 400)
        self.assertNotEqual(fingerprint(REQ), fingerprint(dict(REQ, messages=[])))

    def test_linux_instance_selector(self):
        def read(instance, label):
            text = f"computer.app('application:{instance}').read(window=0).\n1 button {label}"
            return fingerprint(dict(REQ, messages=[dict(role="tool", content=text)]))
        self.assertEqual(read("a" * 32, "AC"), read("b" * 32, "AC"))
        self.assertNotEqual(read("a" * 32, "AC"), read("a" * 32, "Delete"))
        self.assertNotEqual(read("a" * 32, "AC"), read("not-an-id", "AC"))

    def test_remove_service_metadata(self):
        message = dict(content="visible", reasoning_details=[dict(signature="opaque")],
                       tool_calls=[dict(id="external", function=dict(name="read", arguments="{}"))])
        raw = json.dumps(dict(id="external", choices=[dict(message=message)]))
        result = clean_reply(raw, False)
        self.assertNotIn("opaque", result)
        self.assertNotIn("external", result)
        kept = json.loads(result)["choices"][0]["message"]
        self.assertEqual(kept["content"], "visible")
        self.assertEqual(kept["tool_calls"][0]["function"], message["tool_calls"][0]["function"])

    def test_window_selector(self):
        def header(app, char):
            return f"""Window 0: "Chrome", App: "{app}"; computer.app('application:{char * 32}').read(window=0)."""
        def request(text):
            return {"messages": [{"role": "tool", "content": text}]}
        chrome = header("Google Chrome for Testing", "a")
        self.assertEqual(browser_id(request(chrome)), "application:" + "a" * 32)
        with self.assertRaises(ValueError):
            browser_id(request(header("Calculator", "a") + "\nbody: Google Chrome for Testing"))
        with self.assertRaises(ValueError):
            browser_id(request(chrome + "\n" + header("Google Chrome for Testing", "b")))
        user = {"role": "user", "content": chrome}
        other = dict(user, content=header("Google Chrome for Testing", "b"))
        self.assertNotEqual(fingerprint({"messages": [user]}), fingerprint({"messages": [other]}))
        self.assertNotEqual(fingerprint(request(chrome.replace("Window 0", "Window 1"))),
                            fingerprint(request(chrome)))

    def test_wait_for_one_stable_demo_window(self):
        def app(name, *titles):
            return SimpleNamespace(display_name=name, visible_window_count=len(titles),
                                   window_titles=titles, is_running=True)
        portal = app("xdg-desktop-portal-gtk")
        chrome = app("Google Chrome for Testing", "inbox")
        ready = [portal, chrome]
        reads = iter([[chrome, portal], [portal, app("Google Chrome for Testing", "Loading")],
                      ready, [portal, chrome, app("Other")], ready, ready])
        with patch.object(demo_platform.time, "sleep"):
            demo_platform.wait_for_apps(lambda: next(reads), "inbox", attempts=6)
            self.assertEqual(list(reads), [])
            with self.assertRaises(RuntimeError):
                demo_platform.wait_for_apps(lambda: [chrome, portal], "inbox", attempts=2)

    def test_images(self):
        def digest(color, size, count=1):
            buf = io.BytesIO()
            Image.new("RGB", size, color).save(buf, "PNG")
            url = "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()
            return fingerprint(dict(REQ, messages=[dict(role="user", id=color, content=[
                dict(type="image_url", image_url={"url": url})] * count)]))
        self.assertEqual(digest("red", (1, 2)), digest("blue", (1, 2)))
        self.assertNotEqual(digest("red", (1, 2)), digest("red", (2, 1)))
        self.assertNotEqual(digest("red", (1, 2)), digest("red", (1, 2), 2))

    def test_the_agent_runs_the_recorded_model_and_only_recording_has_an_upstream(self):
        for item in run_cassettes.ITEMS:
            for row in Tape(run_cassettes.FOLDER / f"{item}.jsonl").rows:
                self.assertIn(json.dumps(run_cassettes.RECORDED_MODEL), row["reply"])
        for record, upstreams in ((False, []), (True, [run_cassettes.RECORDED_MODEL])):
            # This checks model selection without launching the desktop worker.
            # Keep the real GIO setup on Linux. Windows has no /usr/share.
            menu = patch.object(run_cassettes, "prepare_linux_menu") if os.name == "nt" else nullcontext()
            with menu, patch.dict(os.environ, {run_demo.KEY_VARIABLE: "k"}), patch.object(
                    run_cassettes.subprocess, "run", side_effect=InterruptedError) as worker, patch.object(
                    model_proxy, "handler", wraps=model_proxy.handler) as upstream:
                with self.assertRaises(InterruptedError):
                    run_cassettes.run("calc", record)
            self.assertEqual(worker.call_args.kwargs["env"]["VAYUN_MODEL"], run_cassettes.RECORDED_MODEL)
            self.assertEqual([call.args[0] for call in upstream.call_args_list], upstreams)

    def test_reject_private_response(self):
        tape = Tape(self.path, record=True)
        tape.capture(REQ, b'{"content":"/home/example"}', "application/json")
        with self.assertRaisesRegex(ValueError, "unsafe"):
            tape.finish()
        self.assertFalse(self.path.exists())


if __name__ == "__main__":
    unittest.main()
