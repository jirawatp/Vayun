"""What the three local-model checks share: the page server, a throwaway Chrome window, the driver, results.

Real runs use the driver exactly as the bridge does (``computer_use_agent``'s ``McpConnection``
with ``AgentConfig().mcp_config()``): no other driver copy, no key, no model in the cloud.
Dry runs (``--dry-run``) use stand-ins for the driver and the window and touch nothing.

Run with the bridge's venv, from anywhere:  bridge/.venv/bin/python qa/local-model/<script>.py ...
"""

import argparse
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, urlsplit

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / "bridge"))

PAGES = HERE / "pages"
LINUX = sys.platform.startswith("linux")


def chrome_path(system: str | None = None, environ=os.environ) -> str:
    """Google Chrome's program here (``OSK_CHROME`` overrides): macOS's app, on Windows the first installed of the
    usual places, on Linux (X11) ``OSD_CHROME``, else google-chrome or chromium on PATH (as qa/demo/demo_platform.py
    finds the browser)."""
    if environ.get("OSK_CHROME"):
        return environ["OSK_CHROME"]
    system = system or sys.platform
    if system == "darwin":
        return "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    if system == "win32":
        places = [Path(environ[name]) / "Google" / "Chrome" / "Application" / "chrome.exe"
                  for name in ("PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA") if environ.get(name)]
        return str(next((place for place in places if place.is_file()), places[0] if places else "chrome.exe"))
    return (environ.get("OSD_CHROME") or shutil.which("google-chrome") or shutil.which("chromium")
            or shutil.which("chromium-browser") or "chrome")


CHROME = chrome_path()
CHROME_APP = "Google Chrome"  # the driver's name for it; on Windows not yet checked against the driver's caption
# Linux: the driver gets a window's tree only with the renderer's accessibility on; no keyring wait; no info bar;
# OSD_CHROME_NO_SANDBOX=1 where Ubuntu 24.04 blocks the sandbox for an unprivileged user (the pages are local).
LINUX_FLAGS = ["--force-renderer-accessibility", "--password-store=basic", "--disable-infobars"] + (
    ["--no-sandbox", "--test-type"] if os.environ.get("OSD_CHROME_NO_SANDBOX") == "1" else [])


def arguments(description: str, extra=None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=description)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dry-run", action="store_true", help="stand-ins only: no driver, no window, no model")
    mode.add_argument("--real", action="store_true", help="the real desktop (ask before running)")
    parser.add_argument("--out", type=Path, default=None, help="result file (JSON); default under qa/local-model/results")
    if extra:
        extra(parser)
    return parser.parse_args()


def git_state() -> dict:
    def git(*args):
        return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True).stdout.strip()

    return {"commit": git("rev-parse", "--short", "HEAD"), "dirty": bool(git("status", "--porcelain"))}


def driver_version() -> str | None:
    folder = Path.home() / ".vayun" / "computer-use"
    found = subprocess.run(["git", "-C", str(folder), "rev-parse", "--short", "HEAD"], capture_output=True, text=True)
    return found.stdout.strip() or None


def write_result(name: str, args, result: dict) -> Path:
    """The result file: what ran, on what, the measurements, and each check's verdict."""
    checks = result.get("checks", {})
    result = {
        "check": name,
        "mode": "dry-run" if args.dry_run else "real",
        "when": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "source": git_state(),
        "driver": None if args.dry_run else driver_version(),
        "machine": {"system": sys.platform, "machine": platform.machine(), "python": platform.python_version()},
        **result,
        "verdict": "PASS" if any(c.get("judged", True) for c in checks.values())
                   and all(c.get("pass") for c in checks.values()) else "FAIL",
    }
    out = args.out or HERE / "results" / f"{time.strftime('%Y%m%dT%H%M%S')}_{name}{'_dry' if args.dry_run else ''}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, indent=2, ensure_ascii=False))
    for key, check in checks.items():
        status = "SKIP" if check.get("judged") is False else "PASS" if check.get("pass") else "FAIL"
        print(f"{status}  {key}: {check.get('detail', '')}")
    print(f"{result['verdict']}  -> {out}")
    return out


def check(passed: bool, detail: str, **data) -> dict:
    return {"pass": bool(passed), "detail": detail, **data}


def not_judged(detail: str, **data) -> dict:
    """A check with too little to go on: shown as SKIP, neither passing nor failing the run."""
    return {"pass": True, "judged": False, "detail": detail, **data}


def percentiles(values: list[float]) -> dict:
    if not values:
        return {"n": 0}
    ordered = sorted(values)

    def rank(p):  # nearest rank, as the click benchmark page computes its p95
        return ordered[max(0, min(len(ordered) - 1, -(-len(ordered) * p // 100) - 1))]

    return {"n": len(ordered), "min": round(ordered[0], 1), "p50": round(rank(50), 1), "p90": round(rank(90), 1),
            "p95": round(rank(95), 1), "max": round(ordered[-1], 1), "mean": round(sum(ordered) / len(ordered), 1)}


class PageServer:
    """Serves pages/ plus a little state: GET /state, POST /set (JSON merged in), POST /result, POST /shown."""

    def __init__(self, state: dict | None = None):
        self.state = dict(state or {})
        self.results: list = []
        self.shown: dict[int, float] = {}
        self.shown_where: dict[int, dict] = {}  # what the page said about the round it drew, if anything
        self.lock = threading.Lock()
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                return

            def _send(self, code, body=b"", kind="text/plain"):
                self.send_response(code)
                self.send_header("Content-Type", kind)
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                path = urlsplit(self.path).path
                if path == "/state":
                    with owner.lock:
                        return self._send(200, json.dumps(owner.state).encode(), "application/json")
                page = PAGES / path.lstrip("/")
                if page.parent == PAGES and page.suffix == ".html" and page.is_file():
                    return self._send(200, page.read_bytes(), "text/html; charset=utf-8")
                self._send(404)

            def do_POST(self):
                parts = urlsplit(self.path)
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                with owner.lock:
                    if parts.path == "/set":
                        owner.state.update(json.loads(body or b"{}"))
                    elif parts.path == "/result":
                        owner.results.append(json.loads(body or b"null"))
                    elif parts.path == "/shown":
                        round_ = int(parse_qs(parts.query)["round"][0])
                        owner.shown[round_] = time.monotonic()
                        try:
                            where = json.loads(body) if body else None
                        except ValueError:
                            where = None
                        if isinstance(where, dict):
                            owner.shown_where[round_] = where
                self._send(204)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def set(self, **values):
        with self.lock:
            self.state.update(values)

    def close(self):
        self.server.shutdown()


def quiet_profile(profile: Path) -> None:
    """No "Translate this page?" bubble (it sat over the page's top-right corner) or other offers in the profile."""
    default = profile / "Default"
    default.mkdir(parents=True, exist_ok=True)
    (default / "Preferences").write_text(json.dumps({
        "translate": {"enabled": False}, "translate_blocked_languages": ["en", "zh-CN", "zh"],
        "browser": {"check_default_browser": False}, "credentials_enable_service": False,
        "profile": {"password_manager_enabled": False}}))


class ChromeWindow:
    """One Chrome window of its own profile (a separate Chrome process), closed and deleted afterwards.

    The user's own Chrome, profile and windows are not touched. Opening it brings it to the front once.
    """

    def __init__(self, url: str, title: str, position=(80, 60), size=(720, 560)):
        self.title = title  # the page takes it as its exact window title (``?title=``)
        url += ("&" if "?" in url else "?") + "title=" + quote(title)
        self.profile = Path(tempfile.mkdtemp(prefix="osd-local-model-chrome-"))
        quiet_profile(self.profile)
        self.process = subprocess.Popen(
            [CHROME, f"--user-data-dir={self.profile}", f"--app={url}", "--no-first-run",
             "--no-default-browser-check", "--lang=en-US", "--disable-features=Translate",
             f"--window-position={position[0]},{position[1]}",
             f"--window-size={size[0]},{size[1]}", *(LINUX_FLAGS if LINUX else [])],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            env={**os.environ, "ACCESSIBILITY_ENABLED": "1"} if LINUX else None)

    def close(self):
        self.process.terminate()
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            self.process.kill()
        shutil.rmtree(self.profile, ignore_errors=True)


IDS_MARK = "OSD-WINDOW-IDS"


def titled_code(title: str) -> str:
    """The app ids of the Chrome windows on screen whose title is exactly this one; only those are printed.

    Linux and Windows: the driver lists windows by app on macOS only (elsewhere ``list_windows`` answers "this
    backend does not provide a metadata-only visible window catalogue"); there an app's entry names its one window
    ("1 window 'TITLE'"), and the check's throwaway profile has exactly the page's window."""
    if LINUX or sys.platform == "win32":
        return (f"print({IDS_MARK!r}, [a.id for a in computer.list_apps() "
                f"if {('1 window ' + repr(title))!r} in repr(a)])")
    return (f"print({IDS_MARK!r}, [w.app_id for w in computer.list_windows(app_name={json.dumps(CHROME_APP)}).windows "
            f"if w.title == {json.dumps(title)}])")


async def titled(call, title: str) -> list[int]:
    """The driver's app ids of the windows titled exactly ``title`` (as plan_check's focus case finds its form)."""
    import ast

    result = await call("computer_use", {"title": "Find the check's window", "code": titled_code(title)})
    text = "\n".join(getattr(block, "text", "") or "" for block in result.content)
    for line in text.splitlines():
        if line.strip().startswith(IDS_MARK):
            return [int(value) for value in ast.literal_eval(line.strip()[len(IDS_MARK):].strip())]
    raise RuntimeError("could not list the windows: " + " ".join(text.split())[:300])


async def none_titled(call, title: str) -> None:
    """Before the check's window opens: no window may have its title, else the one found could be yours."""
    found = await titled(call, title)
    if found:
        raise RuntimeError(f"a window titled {title!r} is already open (it may be yours): nothing was done")


async def our_window(call, title: str, wait: float = 10.0) -> int:
    """The app id of the check's own window: the one window titled exactly ``title``.

    An integer: the driver binds computer.app(<id>) to that one running app, so your own Chrome,
    running too, is never reached. Never "Google Chrome", which the driver refuses as ambiguous.
    """
    import asyncio

    end = time.monotonic() + wait
    while True:
        found = await titled(call, title)
        if len(found) == 1:
            return found[0]
        if len(found) > 1 or time.monotonic() >= end:
            raise RuntimeError(f"{len(found)} windows titled {title!r}: cannot tell the check's own; nothing was done")
        await asyncio.sleep(0.5)


async def real_driver():
    from computer_use_agent import AgentConfig
    from computer_use_agent.connection import McpConnection

    connection = McpConnection(AgentConfig().mcp_config())
    await connection.start()
    return connection


def front_app() -> str | None:
    """The app in front by its program's name, as the bridge reads it (``foreground.front_reader``: macOS, Windows)."""
    from openskydive_bridge.foreground import front_reader

    read = front_reader()
    pid = read() if read is not None else None
    if pid is None:
        return None
    return process_name(pid)


def process_name(pid: int, system: str | None = None) -> str:
    """A process's program name (``ps`` on macOS and Linux, ``tasklist`` on Windows), or the pid when not found."""
    if (system or sys.platform) == "win32":
        row = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/FO", "CSV", "/NH"],
                             capture_output=True, text=True).stdout.strip()
        name = row.split('","')[0].strip('"') if row.startswith('"') else ""
        return name or str(pid)
    name = subprocess.run(["ps", "-p", str(pid), "-o", "comm="], capture_output=True, text=True).stdout.strip()
    return name.rsplit("/", 1)[-1] or str(pid)


def wait_until(condition, timeout: float, every: float = 0.05) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if condition():
            return True
        time.sleep(every)
    return condition()
