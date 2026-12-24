"""One demo item on a private Linux Xvfb with the realtime brain (Qwen Omni realtime as the jiuwen agent's model).

  DASHSCOPE_API_KEY=<relay token> VAYUN_QWEN_URL=ws://127.0.0.1:R/api-ws/v1/realtime?model=... \
    bridge/.venv/bin/python qa/demo/run_brain.py --item calc --seed 12 --out DIR

Run inside the same private X server, D-Bus session and desktop menu as run_cassettes.py (see qa/demo/README.md,
"Replay on Linux X11"). The key on this machine is only a relay token: the Mac's live_relay.py holds the key.
The bridge, the agent, its tools and the Authorizer are the product's; only VAYUN_BRAIN differs from a
jiuwen run. DIR gets runs.jsonl, the run's events and brain.jsonl (one line per model call: times, tools, cost).
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_demo  # noqa: E402

ITEMS = tuple(run_demo.ITEMS)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--item", choices=ITEMS, required=True)
    ap.add_argument("--seed", default="12")
    ap.add_argument("--out", required=True)
    ap.add_argument("--cap", default="0.5", help="the brain's own spending cap for this run, in dollars")
    ap.add_argument("--local", action="store_true", help="offer the local model's tools (locate, watch_and_click), "
                    "as the jiuwen+local configuration does; the weights come from HF_HOME, offline")
    ap.add_argument("--voice", help="a folder with request.wav, wait.wav and go.wav (16 kHz mono): the task is said "
                    "to Cloud voice (Qwen, through the same relay), then held and resumed by voice while it runs; needs "
                    "VAYUN_VAD_MODEL and VAYUN_VOICE_MODEL (the local models) and sherpa-onnx")
    ap.add_argument("--plan", default="hold", choices=("hold", "steer", "deictic", "clarify", "interrupt", "answer", "look"),
                    help="what is said while the task runs (run_demo.VOICE_PLANS); steer and deictic need whiteboard-blue; "
                    "look needs look.wav and status.wav")
    ap.add_argument("--screen", action="store_true", help="turn Cloud voice on with both picture switches "
                    "(voice_screen, voice_screen_idle): one small picture with each sentence it hears")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=False)
    token = os.environ.get("DASHSCOPE_API_KEY", "")
    url = os.environ.get("VAYUN_QWEN_URL", "")
    if not token or not url.startswith("ws://127.0.0.1:"):
        raise SystemExit("needs the relay token and a loopback VAYUN_QWEN_URL")
    env = run_demo.agent_env("jiuwen+local" if a.local else "jiuwen", "", None, run_demo.REPO)
    if a.local:  # this machine's backend (NVIDIA), not the Mac's MLX that agent_env names
        env.update(VAYUN_LOCATE_BACKEND="torch", HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
        for k in ("HF_HOME",):
            if os.environ.get(k):
                env[k] = os.environ[k]
    data = out / "share"
    data.mkdir()
    for entry in Path("/usr/share").iterdir():
        if entry.name != "applications":
            (data / entry.name).symlink_to(entry)
    (data / "applications").mkdir()
    calc = Path("/usr/share/applications/org.gnome.Calculator.desktop")
    (data / "applications" / calc.name).symlink_to(calc)
    env.update(XDG_DATA_DIRS=str(data), XDG_DATA_HOME=str(out / "user-data"), DEMO_PRIVATE_XVFB="1",
               VAYUN_RUN_LOGS="off", VAYUN_BRAIN="qwen-omni", VAYUN_QWEN_URL=url,
               DASHSCOPE_API_KEY=token, DASHSCOPE_REGION=os.environ.get("DASHSCOPE_REGION", "cn-beijing"), VAYUN_BRAIN_LOG=str(out / "brain.jsonl"), VAYUN_BRAIN_CAP_USD=a.cap,
               VAYUN_BRAIN_TRACE=str(out / "trace.jsonl"))
    if a.voice:  # the voice session reaches the workspace through the relay too; the ID only has to look valid
        if a.screen:
            env["DEMO_VOICE_SCREEN"] = "1"
        env.update(DEMO_VOICE=str(Path(a.voice).resolve()), DEMO_VOICE_PLAN=a.plan, DASHSCOPE_WORKSPACE_ID="relay",
                   **{k: os.environ[k] for k in ("VAYUN_VAD_MODEL", "VAYUN_VOICE_MODEL") if k in os.environ})
    r = subprocess.run([sys.executable, str(run_demo.HERE / "run_demo.py"), "--worker", "--agent", "jiuwen",
                        "--items", a.item, "--runs", "0", "--seeds", a.seed, "--out", str(out)],
                       cwd=run_demo.REPO / "bridge", env=env)
    runs = out / "runs.jsonl"
    rec = json.loads(runs.read_text().splitlines()[-1]) if runs.exists() else {}
    calls = [json.loads(s) for s in (out / "brain.jsonl").read_text().splitlines()] if (out / "brain.jsonl").exists() else []
    spent = max([c.get("spent", 0) for c in calls] or [0])
    summary = {k: rec.get(k) for k in ("item", "seed", "ok", "valid", "oracle_ok", "wall_s", "ending", "asked", "paused")}
    summary.update(run_demo.claim_check(run_demo.ITEMS[a.item], rec) if rec else {})
    if rec.get("voice"):
        summary["voice"] = {k: rec["voice"][k] for k in ("plan", "stage", "task_text", "cut", "steer_text") if k in rec["voice"]}
    summary.update(brain_calls=sum(1 for c in calls if "call" in c), brain_usd=round(spent, 4), worker_rc=r.returncode)
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    print(json.dumps(summary), flush=True)
    return r.returncode


if __name__ == "__main__":
    sys.exit(main())
