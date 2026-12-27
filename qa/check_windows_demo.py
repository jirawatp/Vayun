"""Exercise the packaged Windows bridge with synthetic data only. Never start the live agent."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Timer


def check(bridge: Path, allow: bool) -> None:
    python = bridge / "runtime/python.exe"
    assert python.is_file() and (bridge / "openskydive_bridge/__main__.py").is_file()
    for name in ("running_apps.py", "voice_models.py"):
        assert not (bridge / "openskydive_bridge" / name).exists()
    with tempfile.TemporaryDirectory() as home:
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "PATH", "COMSPEC") if k in os.environ}
        for name in ("TEMP", "TMP", "VAYUN_HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA"):
            env[name] = home
        env.update(VAYUN_BAR="1", VAYUN_TASK_POLICY="demo-only", VAYUN_PROVIDER="demo",
                   VAYUN_PAUSE_ON_INPUT="1", PYTHONUNBUFFERED="1")
        command = [python, "-B", "-s", "-E", "-m", "openskydive_bridge",
                   "--fake", "--step-delay", "0", "--confirm-all"]
        with subprocess.Popen(command, env=env, cwd=bridge, stdin=subprocess.PIPE,
                              creationflags=subprocess.CREATE_NO_WINDOW,
                              stdout=subprocess.PIPE, text=True, encoding="utf-8") as child:
            def send(kind, **fields):
                line = {"dir": "command", "type": kind, "task": "demo", **fields}
                print(json.dumps(line, ensure_ascii=False), file=child.stdin, flush=True)

            deadline = Timer(45, child.kill)
            deadline.start()
            try:
                send("start", text="ส่งออกรายงานตัวอย่าง", language="th", mode="act")
                approvals = set()
                steps = []
                for line in child.stdout:
                    event = json.loads(line)
                    assert event["type"] not in ("failed", "paused")
                    if event["type"] == "confirm":
                        assert event["id"] not in approvals
                        approvals.add(event["id"])
                        send("answer", id=event["id"], allow=allow)
                    elif event["type"] == "step":
                        steps.append(event["title"])
                    elif event["type"] == "done":
                        assert event["steps"] == len(steps)
                        break
                else:
                    raise AssertionError("The scripted bridge exited without a result")
                child.stdin.close()
                assert child.wait(timeout=10) == 0
            finally:
                deadline.cancel()
                if child.poll() is None:
                    child.kill()
            assert len(approvals) == 2, len(approvals)
            expected = ["Reading the window", "Checking the saved file"]
            if allow:
                expected[1:1] = ["Opening the File menu", "Clicking Export"]
            assert steps == expected, steps
            assert not list(Path(home).rglob("*.jsonl"))
            print(f"Demo OK, allow={allow}, confirmations={len(approvals)}, steps={len(steps)}")


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[1]
    folder = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else root / "src-tauri/target/release/bridge"
    for consent in (False, True):
        check(folder, consent)
