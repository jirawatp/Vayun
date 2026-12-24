"""One cold run per item, in the current checkout, on a dedicated Linux Xvfb."""
import argparse
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from openskydive_bridge.model_config import KEY_VARIABLES

import model_proxy
import run_demo
sys.path.insert(0, str(run_demo.HERE.parent))
from isolated_x11 import require_test_display
from cassette import Tape, replay_handler

ITEMS = ("calc", "form", "inbox", "export", "whiteboard")
FOLDER = Path(__file__).resolve().parent / "cassettes"
# Part of every recorded request's fingerprint: changing it means recording all cassettes again.
RECORDED_MODEL = "anthropic/claude-haiku-5.5"


def run(item, record):
    tape = Tape(FOLDER / f"{item}.jsonl", record=record)
    with tempfile.TemporaryDirectory() as out:
        # Export runs on a real timer. The recorded seven calls took about 13 s longer
        # than instant replies. Restore that cadence without touching the page clock.
        handler = (model_proxy.handler(RECORDED_MODEL, "anthropic", Path(out) / "proxy.jsonl", tape=tape)
                   if record else replay_handler(tape, delay=2 if item == "export" else 0))
        with model_proxy.S(("127.0.0.1", 0), handler) as proxy:
            worker = threading.Thread(target=proxy.serve_forever, daemon=True)
            worker.start()
            try:
                env = run_demo.agent_env("jiuwen", RECORDED_MODEL, proxy.server_port, run_demo.REPO)
                # Give GIO a dedicated desktop menu on both machines. Running windows
                # still come from AT-SPI and the driver reports its entire app list.
                data = Path(out) / "share"
                data.mkdir()
                for entry in Path("/usr/share").iterdir():
                    if entry.name != "applications":
                        (data / entry.name).symlink_to(entry)
                menu = data / "applications"
                menu.mkdir()
                calc = Path("/usr/share/applications/org.gnome.Calculator.desktop")
                (menu / calc.name).symlink_to(calc)
                env.update(XDG_DATA_DIRS=str(data), XDG_DATA_HOME=str(Path(out) / "user-data"))
                env["DEMO_PRIVATE_XVFB"] = "1"
                env["VAYUN_RUN_LOGS"] = "off"
                result = subprocess.run([
                    sys.executable, str(run_demo.HERE / "run_demo.py"), "--worker", "--agent", "jiuwen",
                    "--items", item, "--runs", "0", "--seeds", "2" if item == "export" else "12", "--out", out,
                ], cwd=run_demo.REPO / "bridge", env=env)
            finally:
                proxy.shutdown()
                worker.join()
        if not record:
            tape.finish()
        result.check_returncode()
        rec, = [json.loads(s) for s in (Path(out) / "runs.jsonl").read_text().splitlines()]
        if rec["item"] != item or not all(rec[k] for k in ("ok", "valid", "oracle_ok")):
            raise SystemExit(f"{item}: failed demo or invalid run")
        if record:
            tape.rows[0]["confirmations"] = rec["asked"]
            tape.finish()
        elif rec["asked"] != tape.rows[0]["confirmations"]:
            raise SystemExit(f"{item}: confirmation count changed")
        print(f"{item}: PASS ({len(tape.rows)} calls)", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record-cassettes", action="store_true")
    parser.add_argument("--item", choices=ITEMS)
    args = parser.parse_args()
    credential = os.environ.get(run_demo.KEY_VARIABLE) if args.record_cassettes else None
    require_test_display()
    if credential:
        os.environ[run_demo.KEY_VARIABLE] = credential
    if args.item in (None, "calc") and subprocess.run(
            ["pgrep", "-u", str(os.getuid()), "-x", "gnome-calculato"], stdout=subprocess.DEVNULL).returncode != 1:
        parser.error("use an isolated account with no running Calculator")
    if args.record_cassettes:
        if os.getenv("CI") or not os.getenv(run_demo.KEY_VARIABLE):
            parser.error("recording needs a local credential outside CI")
        if model_proxy.TEST_UPSTREAM and not re.fullmatch(r"127\.0\.0\.1:\d+", model_proxy.TEST_UPSTREAM):
            parser.error("only a loopback relay is permitted")
        FOLDER.mkdir(exist_ok=True)
    else:
        for name in set(KEY_VARIABLES) | {k for k in os.environ if k.endswith("_API_KEY")}:
            os.environ.pop(name, None)
        # OpenRouter profile validation requires a nonempty value even for loopback.
        os.environ[run_demo.KEY_VARIABLE] = secrets.token_hex(16)
    for item in [args.item] if args.item else ITEMS:
        run(item, args.record_cassettes)


if __name__ == "__main__":
    main()
