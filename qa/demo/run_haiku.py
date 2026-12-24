"""One demo item on a private Linux Xvfb with the jiuwen agent and anthropic/claude-haiku-5.5: the brain's baseline.

  OPENROUTER_API_KEY=<relay token> DEMO_PROXY_TEST_UPSTREAM=127.0.0.1:R \
    bridge/.venv/bin/python qa/demo/run_haiku.py --item calc --seed 12 --out DIR

As run_brain.py, in the same private X server and desktop menu; the model goes through model_proxy.py (recording,
model check, OpenRouter's reported cost) to the Mac's key_relay.py over an SSH reverse tunnel, so the key stays on
the Mac. DIR gets runs.jsonl, the run's events, proxy.jsonl and summary.json.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import model_proxy  # noqa: E402
import run_demo  # noqa: E402

MODEL = "anthropic/claude-haiku-5.5"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--item", choices=tuple(run_demo.ITEMS), required=True)
    ap.add_argument("--seed", default="12")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=False)
    if not os.environ.get(run_demo.KEY_VARIABLE) or not (model_proxy.TEST_UPSTREAM or "").startswith("127.0.0.1:"):
        raise SystemExit("needs the relay token and DEMO_PROXY_TEST_UPSTREAM=127.0.0.1:PORT")
    with model_proxy.S(("127.0.0.1", 0), model_proxy.handler(MODEL, "anthropic", str(out / "proxy.jsonl"))) as proxy:
        threading.Thread(target=proxy.serve_forever, daemon=True).start()
        env = run_demo.agent_env("jiuwen", MODEL, proxy.server_port, run_demo.REPO)
        data = out / "share"
        data.mkdir()
        for entry in Path("/usr/share").iterdir():
            if entry.name != "applications":
                (data / entry.name).symlink_to(entry)
        (data / "applications").mkdir()
        calc = Path("/usr/share/applications/org.gnome.Calculator.desktop")
        (data / "applications" / calc.name).symlink_to(calc)
        env.update(XDG_DATA_DIRS=str(data), XDG_DATA_HOME=str(out / "user-data"), DEMO_PRIVATE_XVFB="1",
                   VAYUN_RUN_LOGS="off")
        r = subprocess.run([sys.executable, str(run_demo.HERE / "run_demo.py"), "--worker", "--agent", "jiuwen",
                            "--items", a.item, "--runs", "0", "--seeds", a.seed, "--out", str(out)],
                           cwd=run_demo.REPO / "bridge", env=env)
        proxy.shutdown()
    rec = json.loads((out / "runs.jsonl").read_text().splitlines()[-1]) if (out / "runs.jsonl").exists() else {}
    calls = [json.loads(s) for s in (out / "proxy.jsonl").read_text().splitlines()] if (out / "proxy.jsonl").exists() else []
    summary = {k: rec.get(k) for k in ("item", "seed", "ok", "valid", "oracle_ok", "wall_s", "ending", "asked", "paused")}
    summary.update(run_demo.claim_check(run_demo.ITEMS[a.item], rec) if rec else {})
    summary.update(model_calls=len(calls), usd=round(sum(float((c.get("usage") or {}).get("cost") or 0) for c in calls), 4),
                   model_ok=all(c.get("model_ok") for c in calls), worker_rc=r.returncode)
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    print(json.dumps(summary), flush=True)
    return r.returncode


if __name__ == "__main__":
    sys.exit(main())
