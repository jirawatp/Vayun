"""Linux check: a task begun through the MCP link on a freshly started app, whose bar has never been shown, starts.

  xvfb-run -a -s "-screen 0 1920x1080x24" dbus-run-session -- sh -c 'openbox & sleep 1; \
      bridge/.venv/bin/python qa/linux-remote-start/check.py --app src-tauri/target/debug/vayun'

WebKitGTK runs the bar's page only once its window is first shown, so a request the core sent the page before then
was lost and the client waited in vain (NoAnswer). The app starts in demo mode (VAYUN_FAKE=1) with its settings
and data in a temporary folder and the MCP link on; no model or key. With --check-escape the test sends a single Escape and then a pair on Xvfb.
The default invocation exits 0 when the task begins
within 5 s, as long as the MCP server's client waits (remote_control.ACCEPT_TIMEOUT), and the app is still running,
1 otherwise; it prints how long the answer took. The app's output is left in --out.
"""

import argparse
import asyncio
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from tests.mcp_reference.app_link import AppLink, read_endpoint
from tests.mcp_reference.remote_control import ACCEPT_TIMEOUT, NoAnswer, RemoteControl

ANSWER_S = ACCEPT_TIMEOUT


def wait_for(what, seconds: float):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(0.25)
    return False


async def double_escape(remote: RemoteControl) -> tuple[bool, str]:
    """One Escape must leave the task running. A second must stop it through the app shortcut."""
    await asyncio.sleep(.5)
    # A single key must not stop even after its one-second pairing window.
    for count, delay in enumerate((1.2, .2, .2), 1):
        phase = (await remote.task_status()).get("phase")
        if phase != "working":
            return False, f"before Escape {count} the task was {phase!r}"
        sent = time.monotonic()
        subprocess.run(["xdotool", "key", "Escape"], check=True, timeout=3)
        await asyncio.sleep(delay)
    while time.monotonic() - sent <= 1.5:
        phase = (await remote.task_status()).get("phase")
        if phase == "stopped":
            elapsed = time.monotonic() - sent
            return elapsed <= 1.5, f"task stopped {elapsed:.3f}s after the second Escape"
        await asyncio.sleep(.05)
    return False, f"task was {phase!r} after two Escapes"


async def begin(mcp_file: Path, check_escape: bool = False) -> tuple[bool, str]:
    remote = RemoteControl(lambda: AppLink.open(read_endpoint(mcp_file)), accept_timeout=ANSWER_S)
    asked = time.monotonic()
    try:
        started = await remote.begin("Linux check: begin before the bar was shown", "act")
        took = time.monotonic() - asked
        if check_escape:
            if took > ANSWER_S:
                return False, f"slow task start ({took:.2f}s)"
            return await double_escape(remote)
        await remote.finish("Check done")
        return True, f"a task began through the MCP link on the freshly started app in {took:.2f} s: {started}"
    except NoAnswer:
        return False, f"a task begun through the MCP link on the freshly started app got no answer within {ANSWER_S} s"
    finally:
        await remote.close()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--app", required=True, help="the built app binary")
    ap.add_argument("--out", default=tempfile.mkdtemp(prefix="linux-remote-start-"), help="where the app's output goes")
    ap.add_argument("--check-escape", action="store_true", help="test a single Escape followed by a pair inside a private Xvfb")
    a = ap.parse_args()
    if a.check_escape:
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        from isolated_x11 import require_test_display
        require_test_display()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    home = Path(tempfile.mkdtemp(prefix="vayun-home-"))
    (home / "settings.json").write_text(json.dumps({"mcpEnabled": True}))
    mcp_file = home / "mcp.json"
    env = {k: v for k, v in os.environ.items() if not k.endswith("_API_KEY")}
    env.update(VAYUN_FAKE="1", VAYUN_HOME=str(home), VAYUN_MCP_FILE=str(mcp_file),
               RUST_BACKTRACE="1")
    results: list[tuple[bool, str]] = []
    with open(out / "app.log", "wb") as output:
        app = subprocess.Popen([a.app], stdout=output, stderr=subprocess.STDOUT, env=env)
        try:
            linked = wait_for(mcp_file.exists, 60)
            results.append((linked, "the app wrote its MCP link file within 60 s"))
            if linked:
                results.append(asyncio.run(begin(mcp_file, a.check_escape)))
            results.append((app.poll() is None, "the app is still running"))
        finally:
            app.terminate()
            try:
                app.wait(timeout=10)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()
    for ok, line in results:
        print(("PASS  " if ok else "FAIL  ") + line)
    print(f"app output: {out / 'app.log'}")
    return 0 if all(ok for ok, _ in results) else 1


if __name__ == "__main__":
    sys.exit(main())
