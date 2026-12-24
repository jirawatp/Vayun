"""Smoke check before a live QA run: each agent's own path to the desktop, in about 20 s, no cloud calls.

Run with the bridge venv's python (the one the agents run in):
  python smoke.py --agents default,fast [--no-input] [--json]

Each agent maps to the checks of the path it really takes (AGENT_CHECKS). An agent value not in the
table (a new agent added elsewhere, e.g. "jiuwen" or "jiuwen:plan") gets the shared driver checks and
a note, never an error, so new agents only need a line here to be covered fully.

Checks (each returns ok, what it saw, and the fix when it fails):
  driver@mcp-env  the desktop driver as the default agent reaches it: from a child process with the
                  minimal environment its MCP client passes; Accessibility (tree read) and Screen
                  Recording (screenshot read). Without Screen Recording nothing fails, the agent just
                  works blind from the tree and the form task takes about 4x longer (live run 2).
  driver          the same, from this process's environment (the fast agent's own driver use).
  calc-click      input through the driver takes effect: Calculator opened, the key 7 typed (display must read 7),
                  its All Clear button clicked by element (display must read 0) (skipped with --no-input). Run in the default agent's env.
  capture         SkydiveCapture.app delivers one frame (Screen Recording for that app).
  input-tap       SkydiveInput.app starts its listen-only tap (Input Monitoring for that app).
  click-model     the local click model loads and answers once on the captured frame.
The last three belong to the fast agent (agent/, PR #6); without agent/ in the checkout they are skipped
with a note.
Exit code 0 if every check passed, 1 otherwise.
"""
from __future__ import annotations

import argparse, json, os, re, subprocess, sys, time
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
NO_AX = "accessibility permission unavailable"
NO_SCREEN = "screen recording permission denied"
CLEAR_LABELS = ("全部清除", "All Clear", "AC", "清除", "Clear")
FAST = (REPO / "agent" / "vayun").is_dir()  # the fast agent (PR #6) is in this checkout
NO_FAST = "this checkout has no agent/, so the fast agent's checks are skipped"


@dataclass
class Result:
    check: str
    ok: bool
    detail: str
    fix: str = ""
    seconds: float = 0.0


# --- driver checks run in a child python, so the environment can be the MCP client's ---------------

DRIVER_PROBE = r"""
import json, re, subprocess, time
from computer_use import Computer
import computer_use.paths as p
out = {"driver_root": str(p.repository_root())}
with Computer() as c:
    out["ax_ok"] = %(no_ax)r not in c.app("Finder").read(view="tree").text
    out["screen_ok"] = %(no_screen)r not in c.app("Finder").read(view="both", visual="always").text
    ps = subprocess.run(["ps", "-axo", "command"], capture_output=True, text=True).stdout
    out["driver"] = sorted({l.split(".app/")[0] + ".app" for l in ps.splitlines()
                            if l.startswith("/") and "python" not in l and "Jiuwen CUA.app/Contents/" in l})
    if %(click)r:
        subprocess.run(["open", "-a", "Calculator"], check=True); time.sleep(1.5)
        app = c.app("Calculator")
        def display(tree):
            texts = [t.replace("\u200e", "").replace("\u200f", "").strip()
                     for t in re.findall(r"^\s*\d+ text (.*)$", tree, re.M)]
            return texts[-1] if texts else None
        def clear_button(tree):
            for label in %(labels)r:  # after a digit, Calculator's All Clear turns into Clear
                m = re.search(r"(\d+) button " + re.escape(label) + r"(?:\s|$|\|)", tree)
                if m:
                    return m
        # a key and a click must each change the display: 7 typed, then (All) Clear back to 0.
        # Element numbers expire with every read, so the button is looked up in the latest read.
        app.read(view="tree")
        app.press_key("escape"); time.sleep(0.2); app.press_key("7"); time.sleep(0.4)
        tree = app.read(view="tree").text
        typed, m = display(tree), clear_button(tree)
        if m is None:
            out["click"] = {"error": "no (All) Clear button in the Calculator tree"}
        else:
            r = app.element(int(m.group(1))).click(); time.sleep(0.4)
            out["click"] = {"typed": typed, "cleared": display(app.read(view="tree").text), "ref": m.group(1),
                            "receipt": str(r)[:80]}
print("PROBE " + json.dumps(out))
"""


def mcp_env() -> dict:
    """The environment the default agent's MCP client gives its driver process."""
    try:
        from mcp.client.stdio import get_default_environment
        return dict(get_default_environment())
    except ImportError:
        return {k: os.environ[k] for k in ("HOME", "LOGNAME", "PATH", "SHELL", "USER") if k in os.environ}


def driver_probe(env: dict, click: bool) -> dict:
    code = DRIVER_PROBE % {"no_ax": NO_AX, "no_screen": NO_SCREEN, "click": click, "labels": CLEAR_LABELS}
    r = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, timeout=90)
    for line in r.stdout.splitlines():
        if line.startswith("PROBE "):
            return json.loads(line[6:])
    lines = [l for l in (r.stderr or r.stdout).splitlines() if l.strip() and not l.startswith(("  ", "Effect:"))]
    return {"error": lines[-1][:300] if lines else f"exit {r.returncode}, no output"}  # the exception, not the stack


def click_took_effect(c: dict) -> tuple[bool, str]:
    """Proof that input through the driver lands: the key 7 shows 7, then the All Clear click shows 0.
    A display that was 0 before proves nothing by itself, so both changes are required."""
    if "error" in c:
        return False, c["error"]
    ok = c.get("typed") == "7" and c.get("cleared") == "0"
    return ok, f"key 7 -> display {c.get('typed')!r}; (All) Clear (element {c.get('ref')}) -> display {c.get('cleared')!r}"


def driver_results(name: str, env: dict, click: bool, probe=driver_probe) -> list[Result]:
    t = time.time()
    p = probe(env, click)
    dt = round(time.time() - t, 1)
    if "error" in p:
        return [Result(name, False, f"driver probe failed: {p['error']}", "see the error; is the venv's computer_use installed?", dt)]
    app = ", ".join(p["driver"]) or f"the Jiuwen CUA.app under {p['driver_root']}"
    out = [Result(name, p["ax_ok"] and p["screen_ok"],
                  f"driver {app}: accessibility={'yes' if p['ax_ok'] else 'NO'}, screen recording={'yes' if p['screen_ok'] else 'NO'}",
                  "" if p["ax_ok"] and p["screen_ok"] else
                  f"System Settings > Privacy & Security > {'Accessibility' if not p['ax_ok'] else ''}"
                  f"{' and ' if not p['ax_ok'] and not p['screen_ok'] else ''}"
                  f"{'Screen & System Audio Recording' if not p['screen_ok'] else ''}: add {app}", dt)]
    if click:
        ok, detail = click_took_effect(p.get("click") or {"error": "not run"})
        out.append(Result("calc-click", ok, detail,
                          "" if ok else f"input through {app} did not take effect (Accessibility for it?)", 0.0))
    return out


# --- fast agent helpers -----------------------------------------------------------------------------

_frame = None


def check_capture() -> Result:
    global _frame
    t = time.time()
    try:
        from vayun.streams.screen import ScreenStream, ScreenRecordingPermissionError, helper_path
    except ImportError as e:
        return Result("capture", False, f"vayun not importable: {e}", "install agent[...] into this venv")
    app = Path(helper_path()).parents[2]
    if not app.exists():
        return Result("capture", False, f"{app} not built", "cd agent && native/build.sh")
    try:
        with ScreenStream(region=(0, 0, 400, 300), fps=10) as s:
            f = s.wait_newer(-1, timeout=3.0) or s.latest()
        if f is None:
            return Result("capture", False, "no frame within 3 s", f"Screen & System Audio Recording for {app}", time.time() - t)
        _frame = f.pixels
        return Result("capture", True, f"{app}: frame {f.pixels.shape[1]}x{f.pixels.shape[0]}", "", round(time.time() - t, 1))
    except ScreenRecordingPermissionError as e:
        return Result("capture", False, str(e)[:200], f"System Settings > Privacy & Security > Screen & System Audio Recording: add {app}",
                      round(time.time() - t, 1))
    except Exception as e:  # noqa: BLE001 - report anything else as it is
        return Result("capture", False, f"{type(e).__name__}: {str(e)[:200]}", f"check {app}", round(time.time() - t, 1))


def check_input_tap() -> Result:
    t = time.time()
    try:
        from vayun.executor.watch import InputWatch, InputMonitoringPermissionError
    except ImportError as e:
        return Result("input-tap", False, f"vayun not importable: {e}", "install agent[...] into this venv")
    w = InputWatch(on_user=lambda ev: None)
    app = w.helper.parents[2]
    try:
        w.start()
        w.close()
        return Result("input-tap", True, f"{app}: listen-only tap started", "", round(time.time() - t, 1))
    except InputMonitoringPermissionError:
        return Result("input-tap", False, f"{app}: no Input Monitoring",
                      f"System Settings > Privacy & Security > Input Monitoring: add {app}", round(time.time() - t, 1))
    except FileNotFoundError as e:
        return Result("input-tap", False, str(e), "cd agent && native/build.sh", round(time.time() - t, 1))
    except Exception as e:  # noqa: BLE001
        return Result("input-tap", False, f"{type(e).__name__}: {str(e)[:200]}", f"check {app}", round(time.time() - t, 1))


def check_click_model() -> Result:
    t = time.time()
    try:
        import numpy as np
        from vayun.loop.engines import default_engine, load_engine
        name = default_engine()
        engine = load_engine(name)
        pixels = _frame if _frame is not None else np.zeros((448, 448, 4), np.uint8)
        pt = engine.locate(pixels, "click the blue square")
        return Result("click-model", pt is not None, f"{name} loaded and answered {pt}", "" if pt is not None else "the model returned no point",
                      round(time.time() - t, 1))
    except Exception as e:  # noqa: BLE001
        return Result("click-model", False, f"{type(e).__name__}: {str(e)[:200]}",
                      "download it: cd agent && uv run hf download microsoft/GUI-Actor-2B-Qwen2-VL", round(time.time() - t, 1))


# --- which checks each agent needs --------------------------------------------------------------------

# One line per agent value. "driver@mcp-env": the agent drives the desktop from an MCP child (minimal
# environment); "driver": from its own process. calc-click rides on whichever driver check is listed.
AGENT_CHECKS: dict[str, tuple[str, ...]] = {
    "default": ("driver@mcp-env",),
    "default:anthropic": ("driver@mcp-env",),
    "jiuwen": ("driver@mcp-env",),
    "fast": ("driver", "capture", "input-tap", "click-model"),
}
SHARED = ("driver@mcp-env", "driver")  # for an agent value the table does not know yet
RUNNERS = {"capture": check_capture, "input-tap": check_input_tap, "click-model": check_click_model}


def plan(agents: list[str], fast_available: bool = FAST) -> tuple[list[str], list[str]]:
    """The checks to run, in order and without repeats, and notes for agent values without a line.
    The fast agent's checks are skipped, with a note, where agent/ is not in the checkout."""
    checks, notes = [], []
    for a in agents:
        if a == "fast" and not fast_available:
            notes.append(f"agent 'fast': {NO_FAST}")
            continue
        own = AGENT_CHECKS.get(a)
        if own is None:
            notes.append(f"agent {a!r} has no line in smoke.AGENT_CHECKS: only the shared driver checks run for it")
            own = SHARED
        checks += [c for c in own if c not in checks]
    return checks, notes


def run(agents: list[str], click: bool = True) -> tuple[list[Result], list[str]]:
    checks, notes = plan(agents)
    results: list[Result] = []
    clicked = False
    for c in checks:
        if c in ("driver@mcp-env", "driver"):
            do_click = click and not clicked
            results += driver_results(c, mcp_env() if c == "driver@mcp-env" else os.environ.copy(), do_click)
            clicked = clicked or do_click
        else:
            results.append(RUNNERS[c]())
    return results, notes


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--agents", default="default,fast")
    ap.add_argument("--no-input", action="store_true", help="skip calc-click (no input is sent)")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    os.environ.setdefault("BENCH_GRANTED_DRIVER", "0")
    os.environ.setdefault("COMPUTER_USE_POINTER", "0")
    t = time.time()
    results, notes = run(a.agents.split(","), click=not a.no_input)
    if a.json:
        print(json.dumps({"ok": all(r.ok for r in results), "seconds": round(time.time() - t, 1), "notes": notes,
                          "results": [r.__dict__ for r in results]}, ensure_ascii=False))
    else:
        for r in results:
            print(f"{'PASS' if r.ok else 'FAIL'} {r.check:15s} {r.seconds:5.1f}s  {r.detail}" + (f"\n     fix: {r.fix}" if r.fix else ""))
        for n in notes:
            print(f"NOTE {n}")
        print(f"smoke: {'passed' if all(r.ok for r in results) else 'FAILED'} in {time.time() - t:.1f} s")
    return 0 if all(r.ok for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
