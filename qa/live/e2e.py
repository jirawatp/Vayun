"""End-to-end checks through Vayun's own window: the real app, which starts its own bridge and agent.

  ui-text       type the Calculator request into the app's input and press Return, as a person would;
                passes when the app shows the task done and Calculator's display reads 84.
  pause-resume  the same request; once the app shows the agent working, press Shift through the desktop
                driver (input that is not the agent's). The app must show "Paused" within PAUSE_WITHIN s;
                then Resume is clicked and the task must still finish with 84. If the Shift press lands
                inside one of the agent's own steps it is ignored by design; it is retried up to 3 times.

The app runs with a throwaway VAYUN_HOME (settings there, never the real ones or the keychain), the
default agent through the recording proxy (provider "custom"), microphone off, pause-on-input on. A pause the
test did not cause is recorded as "unprompted" (the known HandsOff issue, see the report), resumed, and makes
the case UNTRUSTED rather than failed. No voice.

Usage (repo root):  python3 qa/live/e2e.py [--cases ui-text,pause-resume] [--model M] [--out DIR]
Needs: the debug app (npx tauri build --debug --no-bundle), ANTHROPIC_API_KEY, the bridge venv, the driver's
Accessibility. Exit 0 all passed, 1 a case failed, 2 untrusted or a precondition missing.
"""
from __future__ import annotations

import argparse, json, os, re, shutil, signal, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
APP_BIN = REPO / "src-tauri" / "target" / "debug" / "vayun"
BRIDGE_PY = REPO / "bridge" / ".venv" / "bin" / "python"
REQUEST = "Compute 12 times 7 in Calculator. Press AC first to clear it."  # bridge_task.TASKS["calc"]
PAUSE_WITHIN = 2.0  # HandsOff checks every 0.25 s; the app needs a moment to draw
POLL = 0.4
YOU_MOVED = "you used the mouse or keyboard"

# ---- reading the app's window --------------------------------------------------------------------

SEGMENT = re.compile(r"^(?:[A-Za-z ]+: )?(\d+) (.+?)(?:, (?:Activate|Actions|Secondary Actions|Help|Value)\b.*)?$")
FOCUS = re.compile(r"Reported AX focus in window \d+ at capture: element (\d+)")
FIELD_ROLES = ("text field", "textfield", "text entry", "文本栏", "文本框", "输入栏", "搜索栏", "edit")
BUTTON_ROLES = ("button", "按钮")


def elements(tree: str) -> list[tuple[int, str]]:
    """(ref, "role label") of every element in a driver tree text."""
    out = []
    for line in tree.splitlines():
        for seg in line.strip().split(" | "):
            m = SEGMENT.match(seg.strip())
            if m:
                out.append((int(m.group(1)), m.group(2).strip()))
    return out


def button(tree: str, label: str) -> int | None:
    for ref, rest in elements(tree):
        if any(rest == f"{r} {label}" or rest.startswith(f"{r} {label} ") for r in BUTTON_ROLES):
            return ref
    return None


def input_field(tree: str) -> int | None:
    for ref, rest in elements(tree):
        if any(rest.startswith(r) for r in FIELD_ROLES):
            return ref
    m = FOCUS.search(tree)  # the view focuses its input when it opens
    return int(m.group(1)) if m else None


def ui_state(tree: str) -> str:
    """The app's phase as its buttons show it (view.ts): language independent."""
    has = lambda label: button(tree, label) is not None
    if has("Resume"):
        return "paused"
    if has("Retry"):
        return "failed"
    if has("Follow up") or (has("Dismiss") and not has("Stop")):
        return "done"
    if has("Pause") or has("Stop"):
        return "running"
    return "idle"


# ---- judging a case from its timeline (pure, self-tested) -------------------------------------------

def judge(case: str, timeline: list[dict], injections: list[float], display: str | None) -> dict:
    """timeline: {"t", "state", "paused_by_input"} entries in time order; injections: times Shift was pressed."""
    reasons, verdict = [], "PASS"
    final = timeline[-1]["state"] if timeline else "none"
    pauses = []
    prev = None
    for e in timeline:
        if e["state"] == "paused" and prev != "paused":
            caused = any(0 <= e["t"] - t <= PAUSE_WITHIN for t in injections)
            pauses.append({"t": e["t"], "caused": caused, "you_moved": e.get("paused_by_input", False)})
        prev = e["state"]
    if final != "done":
        verdict = "FAIL"; reasons.append(f"the app ended in {final!r}, not done")
    if display != "84":
        verdict = "FAIL"; reasons.append(f"Calculator shows {display!r}, not 84")
    if case == "pause-resume":
        caused = [p for p in pauses if p["caused"]]
        if not injections:
            verdict = "FAIL"; reasons.append("the agent was never seen working, so no input was sent")
        elif not caused:
            verdict = "FAIL"; reasons.append(f"no pause within {PAUSE_WITHIN} s of {len(injections)} Shift press(es)")
        else:
            first = caused[0]
            lag = min(first["t"] - t for t in injections if first["t"] >= t)
            reasons.append(f"paused {lag:.2f} s after the Shift press")
            if not first["you_moved"]:
                verdict = "FAIL" if verdict == "PASS" else verdict
                reasons.append("the pause did not say it was the mouse or keyboard")
    unprompted = [p for p in pauses if not p["caused"]]
    if unprompted and verdict == "PASS":
        verdict = "UNTRUSTED"
    if unprompted:
        reasons.append(f"{len(unprompted)} unprompted pause(s), resumed (known HandsOff issue)")
    return {"case": case, "verdict": verdict, "reasons": reasons, "pauses": pauses, "final": final, "display": display}


def should_inject(state: str, t: float, timeline: list[dict], injections: list[float]) -> bool:
    """Press Shift while the agent works, until a pause follows one press: at most 3, PAUSE_WITHIN apart."""
    if state != "running" or len(injections) >= 3:
        return False
    if injections and any(e["state"] == "paused" and e["t"] >= injections[0] for e in timeline):
        return False
    return not injections or t - injections[-1] > PAUSE_WITHIN


# ---- running the app ------------------------------------------------------------------------------

def settings(model: str) -> dict:
    return {"model": {"provider": "custom", "model": model}, "micOn": False, "confirmRisky": True,
            "pauseOnInput": True, "keepHistory": False, "privateMode": True, "showShortcutHints": False}


def app_env(home: Path, port: int, key: str) -> dict:
    env = {k: v for k, v in os.environ.items() if not k.endswith("_API_KEY") and not k.startswith("VAYUN_")
           and k != "ANTHROPIC_BASE_URL"}
    env.update(VAYUN_HOME=str(home), VAYUN_BRIDGE_DIR=str(REPO / "bridge"),
               VAYUN_API_BASE=f"http://127.0.0.1:{port}/v1/", VAYUN_API_KEY=key,
               BENCH_GRANTED_DRIVER="0", COMPUTER_USE_POINTER="0")
    return env


def preconditions() -> list[str]:
    miss = []
    if not APP_BIN.exists():
        miss.append(f"{APP_BIN} not built: npx tauri build --debug --no-bundle (Rust from rustup on PATH)")
    if not os.environ.get("ANTHROPIC_API_KEY"):
        miss.append("ANTHROPIC_API_KEY is not set")
    if not BRIDGE_PY.exists():
        miss.append(f"{BRIDGE_PY} missing (the bridge venv)")
    if subprocess.run(["pgrep", "-x", "vayun"], capture_output=True).returncode == 0:
        miss.append("another Vayun is running: quit it first (shortcuts and the overlay would clash)")
    return miss


class App:
    def __init__(self, env: dict, log: Path):
        self.log = open(log, "w")
        self.proc = subprocess.Popen([str(APP_BIN)], env=env, stdout=self.log, stderr=subprocess.STDOUT,
                                     start_new_session=True)

    def close(self):
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
        self.log.close()


def read_app(c, pid: int) -> str:
    try:
        return c.app(pid).read(view="tree").text
    except Exception as e:  # noqa: BLE001 - the window may be between states; the poll retries
        return f"(read failed: {type(e).__name__}: {str(e)[:120]})"


def run_case(case: str, env: dict, out: Path, timeout: float) -> dict:
    sys.path.insert(0, str(HERE))
    import bridge_task
    from computer_use import Computer
    scratch = Path(tempfile.mkdtemp(prefix="e2e-"))
    pre, _, _ = bridge_task.prepare("calc", scratch)
    if not pre["reset_ok"]:
        return {"case": case, "verdict": "UNTRUSTED", "reasons": ["Calculator did not reset to 0"], "pauses": []}
    app = App(env, out / f"{case}.app.log")
    timeline, injections, trees = [], [], []
    t0 = time.monotonic()
    try:
        with Computer() as c:
            tree, field = "", None
            while time.monotonic() - t0 < 30 and field is None:  # the window and its bridge come up
                time.sleep(1.0)
                tree = read_app(c, app.proc.pid)
                field = input_field(tree)
            (out / f"{case}.tree-start.txt").write_text(tree)
            if field is None:
                return {"case": case, "verdict": "FAIL", "reasons": ["no input field in the app's window within 30 s"],
                        "pauses": [], "tree": f"{case}.tree-start.txt"}
            a = c.app(app.proc.pid)
            el = a.element(field)
            el.click(); el.type_text(REQUEST); a.press_key("return")
            t_submit = time.monotonic()
            while time.monotonic() - t_submit < timeout:
                time.sleep(POLL)
                tree = read_app(c, app.proc.pid)
                state = ui_state(tree)
                t = round(time.monotonic() - t_submit, 2)
                timeline.append({"t": t, "state": state, "paused_by_input": YOU_MOVED in tree})
                trees.append(f"--- t={t} {state}\n{tree}")
                if state in ("done", "failed"):
                    break
                if state == "paused":
                    if case == "pause-resume" and injections and t - injections[-1] <= PAUSE_WITHIN + 1:
                        time.sleep(0.5)  # seen; then resume as a person would
                    ref = button(tree, "Resume")
                    if ref is not None:
                        c.app(app.proc.pid).element(ref).click()
                    continue
                if case == "pause-resume" and should_inject(state, t, timeline, injections):
                    c.press_key("shift")
                    injections.append(round(time.monotonic() - t_submit, 2))
    finally:
        app.close()
        (out / f"{case}.timeline.txt").write_text("\n".join(trees))
    display = bridge_task.calc_display(bridge_task.calc_tree())
    r = judge(case, timeline, injections, display)
    r.update(injections=injections, seconds=round(time.monotonic() - t0, 1))
    return r


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--cases", default="ui-text,pause-resume")
    ap.add_argument("--model", default="claude-sonnet-5-5")
    ap.add_argument("--timeout", type=float, default=120)
    ap.add_argument("--out", default=str(HERE / "results" / time.strftime("e2e-%Y%m%dT%H%M%S")))
    a = ap.parse_args()
    miss = preconditions()
    if miss:
        print("E2E PRECONDITIONS:", *miss, sep="\n  ", file=sys.stderr)
        return 2
    out = Path(a.out).resolve(); out.mkdir(parents=True, exist_ok=True)
    s = __import__("socket").socket(); s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]; s.close()
    proxy = subprocess.Popen([sys.executable, str(HERE / "rec_proxy.py"), str(port), str(out / "proxy.jsonl")])
    home = Path(tempfile.mkdtemp(prefix="osd-home-"))
    results = []
    try:
        for case in a.cases.split(","):
            shutil.rmtree(home, ignore_errors=True); home.mkdir()
            (home / "settings.json").write_text(json.dumps(settings(a.model)))
            env = app_env(home, port, os.environ["ANTHROPIC_API_KEY"])
            r = run_case(case, env, out, a.timeout)
            results.append(r)
            print(f"{r['verdict']:9s} {case}: " + "; ".join(r["reasons"]), flush=True)
    finally:
        proxy.terminate()
        shutil.rmtree(home, ignore_errors=True)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=REPO, capture_output=True, text=True).stdout.strip()
    vs = {r["verdict"] for r in results}
    overall = "FAIL" if "FAIL" in vs else "UNTRUSTED" if "UNTRUSTED" in vs else "PASS"
    (out / "e2e.json").write_text(json.dumps({"commit": commit, "model": a.model, "overall": overall,
                                              "results": results}, indent=1, ensure_ascii=False))
    print(f"e2e: {overall} ({out})")
    return {"PASS": 0, "FAIL": 1}.get(overall, 2)


if __name__ == "__main__":
    sys.exit(main())
