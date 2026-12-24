"""Offline self-test of the suite's reset and success checks and of smoke.py's failure reporting (no input, no cloud).

Runs with any python 3.11+ (standard library only): python3 qa/live/selftest.py. The checks of the fast
agent's smoke steps need agent/ importable; without it they print SKIP with the reason and do not fail.
- form: a real form page server (form_page.py); operations are POSTed over HTTP like the page's own clicks; the reset state
  must be {} and only the full goal state passes; a double star toggle (a failure seen before) must fail.
- calc: the display rule on tree text shaped like a real read: only the display line counts, exactly 84.
"""
import argparse
import json, sys, urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from bridge_task import FORM_GOAL, calc_display  # noqa: E402
from form_page import DryPage  # noqa: E402


def post(page, op):
    req = urllib.request.Request(page.url + "act", data=json.dumps(op).encode(), method="POST",
                                 headers={"Content-Type": "application/json"})
    urllib.request.urlopen(req).read()


def form_case(ops):
    page = DryPage().start()
    try:
        assert page.state == {}, page.state
        for op in ops:
            post(page, op)
        return json.loads(urllib.request.urlopen(page.url + "state").read()) == FORM_GOAL
    finally:
        page.close()


TREE = """Window 0: "Calculator", computer.app('instance:A84B-1:51').read(window=0).
\t\tRegion: 3 scroll area
\t\t\t\t4 text \u200e12\u200e\u00d7\u200e7
\t\t\tRegion: 5 scroll area
\t\t\t\t6 text \u200e{}
\t\t\t7 button Delete | 8 button AC
\t\t\t11 button 7 | 12 button 8 | 13 button 9     | 14 button 84x
"""

DESCRIBED_TREE = """0 standard window Calculator, Actions: "AXRaise"
\t\t\tRegion: 4 scroll area
\t\t\t\t5 text Description: Last Expression, Value: \u200e12\u200e\u00d7\u200e7
\t\t\tRegion: 6 scroll area
\t\t\t\t7 text Description: Edit field, Value: \u200e{}
\t\t\t8 button Delete | 9 button All Clear
34 unknown (focusable, reports focus) Description: Edit field, Value description: 84
"""

full = [{"op": "name", "value": "Ada"}, {"op": "fruit", "value": "Banana"}, {"op": "star"}, {"op": "submit"}]
checks = {
    "form: full goal passes": form_case(full) is True,
    "form: star clicked twice fails": form_case(full[:3] + [{"op": "star"}, {"op": "submit"}]) is False,
    "form: not submitted fails": form_case(full[:3]) is False,
    "form: wrong fruit fails": form_case([full[0], {"op": "fruit", "value": "Apple"}, *full[2:]]) is False,
    "calc: display 84 passes": calc_display(TREE.format("84")) == "84",
    "calc: 0, 184, 8.4, 840 are not 84; 84 elsewhere in the tree is ignored": all(
        calc_display(TREE.format(v)) != "84" for v in ("0", "184", "8.4", "840")),
    "calc: reset reads 0": calc_display(TREE.format("0")) == "0",
    "calc: a display with a description (driver a42ba92) reads its value, not the expression above it": all(
        calc_display(DESCRIBED_TREE.format(v)) == v for v in ("84", "0", "1,234")),
}

# smoke.py: the agent table, and that each check fails with the right fix when its piece is missing
import os, smoke  # noqa: E402

skips = {}
checks_, notes_ = smoke.plan(["default", "fast", "jiuwen:plan", "default"], fast_available=True)
checks["smoke: plan dedupes and an unknown agent gets the shared checks with a note"] = (
    checks_ == ["driver@mcp-env", "driver", "capture", "input-tap", "click-model"]
    and len(notes_) == 1 and "jiuwen:plan" in notes_[0])
checks_, notes_ = smoke.plan(["default", "fast"], fast_available=False)
checks["smoke: without agent/ the fast agent's checks are skipped with a note, the default agent's kept"] = (
    checks_ == ["driver@mcp-env"] and len(notes_) == 1 and "no agent/" in notes_[0])
fake = lambda ax, sc, click=None: (lambda env, c: {"driver_root": "/x", "driver": ["/x/Jiuwen CUA.app"], "ax_ok": ax,
                                                   "screen_ok": sc, **({"click": click} if click else {})})
r = smoke.driver_results("driver@mcp-env", {}, False, fake(True, False))
checks["smoke: driver without Screen Recording fails and names the setting and app"] = (
    not r[0].ok and "Screen & System Audio Recording" in r[0].fix and "/x/Jiuwen CUA.app" in r[0].fix
    and "Accessibility" not in r[0].fix)
r = smoke.driver_results("driver", {}, True, fake(True, True, {"typed": "7", "cleared": "7", "ref": "37"}))
checks["smoke: a click that does not take effect fails calc-click"] = r[0].ok and r[1].check == "calc-click" and not r[1].ok
checks["smoke: calc-click needs both changes: 7 then 0 passes; 0 before the click proves nothing"] = (
    smoke.click_took_effect({"typed": "7", "cleared": "0"})[0]
    and not smoke.click_took_effect({"typed": "0", "cleared": "0"})[0]
    and not smoke.click_took_effect({"error": "no All Clear button"})[0])
try:
    import vayun.streams.screen as screen  # noqa: E402 - the fast agent (agent/)
except ImportError:
    screen = None
if screen is None:
    for name in ("smoke: a missing input helper fails input-tap with the build command",
                 "smoke: a missing capture helper fails capture with the build command"):
        skips[name] = "vayun (agent/) is not importable here"
else:
    os.environ["VAYUN_INPUT_HELPER"] = "/nonexistent/SkydiveInput.app/Contents/MacOS/skydive-input"
    r = smoke.check_input_tap()
    checks["smoke: a missing input helper fails input-tap with the build command"] = not r.ok and "native/build.sh" in r.fix
    del os.environ["VAYUN_INPUT_HELPER"]
    real_helper = screen.helper_path
    screen.helper_path = lambda: Path("/nonexistent/SkydiveCapture.app/Contents/MacOS/skydive-capture")
    r = smoke.check_capture()
    checks["smoke: a missing capture helper fails capture with the build command"] = not r.ok and "native/build.sh" in r.fix
    screen.helper_path = real_helper


# verdict.py: the rules on synthetic summaries, baseline writing only on request
import subprocess, tempfile, verdict  # noqa: E402


def cfg(key, ok, valid, wall=10.0, calls=5):
    task, agent = key.split("/", 1)
    return {"key": key, "task": task, "agent": agent, "warm_ok": ok, "warm_valid": valid, "wall_s_med": wall, "calls_med": calls}


def summ(*cs, model="m1", commit="c1", dirty=False):
    return {"commit": commit, "model": model, "dirty": dirty, "configs": list(cs)}


base = {"configs": {"form/default": {**verdict.config_numbers(cfg("form/default", 3, 3)), "commit": "c0", "model": "m1", "source": "x"},
                    "click/fast": {"success": 1.0, "warm_ok": 3, "warm_valid": 3, "clicks_per_min": 147,
                                   "reaction_mean_ms": 397.0, "accuracy_pct": 98.7, "model": "m1"}}}
J = lambda *cs, **kw: verdict.judge(summ(*cs, **kw), base, 3)
row = lambda v, k: next(r for r in v["rows"] if r["key"] == k)
checks["verdict: same numbers pass, exit 0 (a config missing from the run is NOT_RUN, not a failure)"] = (
    J(cfg("form/default", 3, 3))["exit_code"] == 0 and row(J(cfg("form/default", 3, 3)), "click/fast")["verdict"] == "NOT_RUN")
checks["verdict: success 2/3 below 3/3 fails, exit 1"] = J(cfg("form/default", 2, 3))["overall"] == "FAIL" and J(cfg("form/default", 2, 3))["exit_code"] == 1
checks["verdict: 31 % slower is SLOWER, 29 % is not"] = (
    row(J(cfg("form/default", 3, 3, wall=13.1)), "form/default")["verdict"] == "SLOWER"
    and row(J(cfg("form/default", 3, 3, wall=12.9)), "form/default")["verdict"] == "PASS")
checks["verdict: 3 more cloud calls is SLOWER, 2 more is not"] = (
    row(J(cfg("form/default", 3, 3, calls=8)), "form/default")["verdict"] == "SLOWER"
    and row(J(cfg("form/default", 3, 3, calls=7)), "form/default")["verdict"] == "PASS")
checks["verdict: 1 of 3 warm runs valid is UNTRUSTED, exit 2"] = J(cfg("form/default", 1, 1))["exit_code"] == 2
checks["verdict: another model is UNTRUSTED"] = row(J(cfg("form/default", 3, 3), model="m2"), "form/default")["verdict"] == "UNTRUSTED"
clk = {"key": "click/fast", "task": "click", "agent": "fast", "warm_ok": 3, "warm_valid": 3,
       "clicks_per_min_med": 147, "reaction_mean_ms_med": 397.0, "accuracy_pct_med": 92.0}
checks["verdict: click accuracy 6.7 points lower fails"] = row(J(clk), "click/fast")["verdict"] == "FAIL"
checks["verdict: the click benchmark (no cloud model) ignores the model"] = (
    row(J({**clk, "accuracy_pct_med": 98.7}, model="m2"), "click/fast")["verdict"] == "PASS")
checks["verdict: an unknown agent value gets NO_BASELINE; nothing compared is exit 2"] = (
    row(J(cfg("form/jiuwen:plan", 3, 3)), "form/jiuwen:plan")["verdict"] == "NO_BASELINE"
    and verdict.judge(summ(cfg("form/jiuwen:plan", 3, 3)), {"configs": {}}, 3)["exit_code"] == 2)
with tempfile.TemporaryDirectory() as td:
    bp = Path(td) / "baseline.json"
    verdict.write_baseline(bp, [("a", summ(cfg("form/default", 3, 3), cfg("calc/fast", 0, 3)))])
    verdict.write_baseline(bp, [("b", summ(cfg("calc/default", 2, 2, wall=17.0), commit="c2"))])
    b = json.loads(bp.read_text())["configs"]
    checks["baseline: later writes keep other keys, skip 0-success configs, bind commit and model"] = (
        set(b) == {"form/default", "calc/default"} and b["calc/default"]["commit"] == "c2" and b["form/default"]["model"] == "m1")
    out = Path(td) / "run"; (out / "tasks").mkdir(parents=True)
    (out / "meta.json").write_text(json.dumps({"preflight": {"repo": {"commit": "c3", "dirty": True}}, "model": "m1",
                                               "engine": "e", "warm": 3}))
    before = bp.read_text()
    r1 = subprocess.run([sys.executable, str(Path(__file__).parent / "summarize.py"), str(out), "--baseline", str(bp),
                         "--qally", "/nonexistent"], capture_output=True, text=True)
    r2 = subprocess.run([sys.executable, str(Path(__file__).parent / "summarize.py"), str(out), "--baseline", str(bp),
                         "--qally", "/nonexistent", "--write-baseline"], capture_output=True, text=True)
    checks["baseline: unchanged without --write-baseline, and refused for a dirty run"] = (
        bp.read_text() == before and r1.returncode == 2 and r2.returncode == 2 and "uncommitted" in r2.stderr)


# e2e.py: reading the app's window and judging a case, on synthetic driver trees and timelines
import e2e  # noqa: E402

HEAD = 'App: "vayun".\nReported AX focus in window 1 at capture: element 7.\n0 standard window Vayun\n'
T_IDLE = HEAD + "\t\t7 text field Ask Vayun, Activate: perform_action(\"AXPress\")\n\t\t8 button Run"
T_RUN = HEAD + "\t\t3 text Working | 4 button Expand | 5 button Pause | 6 button Stop"
T_PAUSED = HEAD + "\t\t3 text Paused: you used the mouse or keyboard\n\t\t4 button Resume | 6 button Stop"
T_DONE = HEAD + "\t\t3 text 84 | 4 button Follow up | 5 button Dismiss"
T_FAIL = HEAD + "\t\t3 text Stopped | 4 按钮 Retry | 5 按钮 Expand | 6 按钮 Dismiss"
checks["e2e: the app's phase is read from its buttons (also with localized roles)"] = (
    [e2e.ui_state(t) for t in (T_IDLE, T_RUN, T_PAUSED, T_DONE, T_FAIL)] == ["idle", "running", "paused", "done", "failed"])
checks["e2e: the input is found by role, else by the reported focus; Resume by label"] = (
    e2e.input_field(T_IDLE) == 7 and e2e.input_field(HEAD + "\t\t7 group") == 7 and e2e.button(T_PAUSED, "Resume") == 4
    and e2e.button(T_RUN, "Resume") is None)
tl = lambda *st: [{"t": t, "state": x, "paused_by_input": x == "paused"} for t, x in st]
ok_run = tl((0.4, "running"), (1.2, "running"), (2.0, "paused"), (2.8, "running"), (6.0, "done"))
checks["e2e: ui-text passes on done + 84, fails on 83 or on a failed end"] = (
    e2e.judge("ui-text", tl((1, "running"), (5, "done")), [], "84")["verdict"] == "PASS"
    and e2e.judge("ui-text", tl((1, "running"), (5, "done")), [], "83")["verdict"] == "FAIL"
    and e2e.judge("ui-text", tl((1, "running"), (5, "failed")), [], "84")["verdict"] == "FAIL")
checks["e2e: pause-resume passes when a pause follows the Shift press within 2 s, then done + 84"] = (
    e2e.judge("pause-resume", ok_run, [1.3], "84")["verdict"] == "PASS")
checks["e2e: pause-resume fails with no pause after the press, or no press at all"] = (
    e2e.judge("pause-resume", tl((1, "running"), (6, "done")), [1.3, 3.5], "84")["verdict"] == "FAIL"
    and e2e.judge("pause-resume", tl((6, "done")), [], "84")["verdict"] == "FAIL")
checks["e2e: a pause nobody caused makes a passing case UNTRUSTED"] = (
    e2e.judge("ui-text", tl((1, "running"), (2, "paused"), (3, "running"), (6, "done")), [], "84")["verdict"] == "UNTRUSTED")
checks["e2e: Shift is pressed while running, 2 s apart, at most 3, and not after a pause it caused"] = (
    e2e.should_inject("running", 1.0, [], []) and not e2e.should_inject("running", 2.0, [], [1.0])
    and e2e.should_inject("running", 3.1, [], [1.0]) and not e2e.should_inject("running", 9, [], [1, 4, 7])
    and not e2e.should_inject("running", 4.0, tl((1.5, "paused")), [1.0])
    and e2e.should_inject("running", 1.0, tl((0.5, "paused")), [])
    and not e2e.should_inject("paused", 1.0, [], []))
env = e2e.app_env(Path("/h"), 9, "k")
checks["e2e: the app gets a throwaway home, the proxy and only the custom key"] = (
    env["VAYUN_HOME"] == "/h" and env["VAYUN_API_BASE"] == "http://127.0.0.1:9/v1/"
    and env["VAYUN_API_KEY"] == "k" and "ANTHROPIC_API_KEY" not in env
    and e2e.settings("m")["model"] == {"provider": "custom", "model": "m"} and e2e.settings("m")["micOn"] is False)

# run.py: which provider and address each agent value gets
import run  # noqa: E402

os.environ["ANTHROPIC_API_KEY"], saved_key = "k-test", os.environ.get("ANTHROPIC_API_KEY")
e_custom, e_anth = run.agent_env("default", "m", 9), run.agent_env("default:anthropic", "m", 9)
e_jiuwen = run.agent_env("jiuwen", "m", 9)
try:
    run.agent_env("fast", "m", 9)
    fast_refused = False
except SystemExit:
    fast_refused = True
if saved_key is None:
    del os.environ["ANTHROPIC_API_KEY"]
else:
    os.environ["ANTHROPIC_API_KEY"] = saved_key
checks["run: default and default:anthropic are the classic agent (the baseline's), jiuwen the bridge's default; "
       "fast is refused for calc and form (the bridge stops on it)"] = (
    e_custom["VAYUN_AGENT"] == "classic" and e_anth["VAYUN_AGENT"] == "classic"
    and e_jiuwen["VAYUN_AGENT"] == "jiuwen" and e_jiuwen["VAYUN_PROVIDER"] == "custom" and fast_refused)
checks["run: default goes OpenAI-compatible through the proxy; default:anthropic uses provider anthropic, "
       "its address replaced by the proxy only through QA_ANTHROPIC_BASE"] = (
    e_custom["VAYUN_PROVIDER"] == "custom" and e_custom["VAYUN_API_BASE"] == "http://127.0.0.1:9/v1/"
    and "QA_ANTHROPIC_BASE" not in e_custom
    and e_anth["VAYUN_PROVIDER"] == "anthropic" and e_anth["QA_ANTHROPIC_BASE"] == "http://127.0.0.1:9"
    and e_anth["ANTHROPIC_API_KEY"] == "k-test" and "VAYUN_API_BASE" not in e_anth)

from bridge_task import answer_for  # noqa: E402

CONFIRM_EV = {"dir": "event", "type": "confirm", "task": "qa1", "id": "c2", "question": "Submit the form?", "allow": "Submit"}
checks["bridge_task: a question is answered Allow, Skip, or not at all (--confirm off), and nothing else is answered"] = (
    answer_for(CONFIRM_EV, "allow", "qa1") == {"type": "answer", "task": "qa1", "id": "c2", "allow": True}
    and answer_for(CONFIRM_EV, "skip", "qa1") == {"type": "answer", "task": "qa1", "id": "c2", "allow": False}
    and answer_for(CONFIRM_EV, "off", "qa1") is None
    and answer_for({"type": "step", "task": "qa1"}, "allow", "qa1") is None)
try:
    from openskydive_bridge.protocol import parse_command  # noqa: E402 - the bridge's own reading of a command
except ImportError:
    skips["bridge_task: the answer is a command the bridge accepts"] = "openskydive_bridge is not importable here"
else:
    checks["bridge_task: the answer is a command the bridge accepts"] = parse_command(
        json.dumps({"dir": "command", **answer_for(CONFIRM_EV, "allow", "qa1")})) is not None

# Review of this PR: arguments that would run the whole suite by mistake, and runs that pass with no result.
import contextlib  # noqa: E402


class Reached(Exception):
    pass


def refused_before_preflight(*argv):
    """run.py with these arguments stops at the argument check, before preflight (and so before any run)."""
    saved_argv, saved_pf = sys.argv, run.preflight
    sys.argv = ["run.py", *argv]
    run.preflight = lambda *a, **kw: (_ for _ in ()).throw(Reached())
    try:
        with open(os.devnull, "w") as quiet, contextlib.redirect_stderr(quiet):
            run.main()
    except SystemExit as e:
        return e.code == 2
    except Reached:
        return False
    finally:
        sys.argv, run.preflight = saved_argv, saved_pf
    return False


checks["run: --smoke-only with --no-smoke is refused before anything runs"] = refused_before_preflight("--smoke-only", "--no-smoke")
checks["run: --warm 0 is refused before anything runs"] = refused_before_preflight("--warm", "0")
with tempfile.TemporaryDirectory() as td:
    stub = Path(td) / "python"
    stub.write_text("#!/bin/sh\nexit 3\n"); stub.chmod(0o755)
    args = argparse.Namespace(model="m", bridge_python=str(stub), warm=1, confirm="allow", diag=False)
    saved_key = os.environ.get("ANTHROPIC_API_KEY")
    os.environ["ANTHROPIC_API_KEY"] = "k-test"  # agent_env reads it; the stub sends nothing
    try:
        with open(os.devnull, "w") as quiet, contextlib.redirect_stdout(quiet):
            rc = run.run_cloud(args, Path(td), "calc", "default", 9)
    finally:
        if saved_key is None:
            del os.environ["ANTHROPIC_API_KEY"]
        else:
            os.environ["ANTHROPIC_API_KEY"] = saved_key
    checks["run: a task run that crashes gives back its exit code"] = rc == 3
def overall(*args, **kw):
    try:
        return verdict.judge(*args, **kw)["overall"]
    except TypeError as e:  # a verdict.py that does not know the arguments
        return f"TypeError: {e}"


checks["verdict: a planned config with no result is not a PASS, though another passes"] = (
    overall(summ(cfg("form/default", 3, 3)), base, 3, planned=["form/default", "calc/default"]) == "UNTRUSTED")
checks["verdict: a config whose task run crashed is not a PASS"] = (
    overall(summ(cfg("form/default", 3, 3)), base, 3, planned=["form/default"], exits={"form/default": 1}) == "UNTRUSTED")
checks["verdict: no warm runs planned (--warm 0) is not a PASS"] = overall(summ(cfg("form/default", 0, 0)), base, 0) != "PASS"
with tempfile.TemporaryDirectory() as td:
    out = Path(td); (out / "tasks").mkdir()
    (out / "meta.json").write_text(json.dumps({"preflight": {"repo": {"commit": "c3", "dirty": False}}, "model": "m1", "engine": "e",
                                               "warm": 3, "planned": ["form/default"], "exits": {"form/default": 1}}))
    r = subprocess.run([sys.executable, str(Path(__file__).parent / "summarize.py"), str(out), "--baseline", str(Path(td) / "none.json"),
                        "--qally", "/nonexistent"], capture_output=True, text=True)
    checks["summarize: a planned task that left no result is named, and the run does not pass"] = (
        r.returncode != 0 and "NO_RESULT" in r.stdout and "exited 1" in r.stdout)

# Second review of PR #18.
checks["verdict: a config with no baseline that fails every warm run is not a PASS, though another passes"] = (
    overall(summ(cfg("form/default", 3, 3), cfg("form/default:anthropic", 0, 3)), base, 3) == "FAIL")
checks["verdict: a config with no baseline is held to every valid warm run succeeding"] = (
    overall(summ(cfg("form/default:anthropic", 2, 3)), {"configs": {}}, 3) == "FAIL"
    and overall(summ(cfg("form/default:anthropic", 3, 3)), {"configs": {}}, 3) == "NO_BASELINE")
checks["verdict: a config with no baseline and too few valid runs is UNTRUSTED"] = (
    overall(summ(cfg("form/default:anthropic", 1, 1)), {"configs": {}}, 3) == "UNTRUSTED")
checks["verdict: a cold run that failed is not a PASS"] = (
    overall(summ({**cfg("form/default", 3, 3), "cold": [{"ok": False, "valid": True, "wall_s": 9, "calls": 4}]}), base, 3) == "FAIL")
try:
    from bridge_task import outcome  # noqa: E402
except ImportError:
    outcome = None
checks["bridge_task: a run that ends failed or timed out is not a success, though the app looks right"] = (
    outcome is not None and outcome("failed", True, True, None) == (False, True)
    and outcome("timeout", True, True, None) == (False, True) and outcome("done", True, True, None) == (True, True))
try:
    from bridge_task import belongs  # noqa: E402
except ImportError:
    belongs = None
checks["bridge_task: an event of an earlier run does not end this one"] = (
    belongs is not None and not belongs({"type": "stopped", "task": "qa1"}, "qa2") and belongs({"type": "done", "task": "qa2"}, "qa2"))
checks["run: a task or agent name it does not know is refused before anything runs"] = (
    refused_before_preflight("--tasks", "calc,fomr") and refused_before_preflight("--agents", "defualt"))
import bridge_task  # noqa: E402
from unittest import mock  # noqa: E402


def recorded_agent(*agent, bridge=mock.DEFAULT):
    """The agent bridge_task.py writes in runs.jsonl for these arguments, or "refused" (no bridge starts)."""
    done = dict.fromkeys(("run", "wall_s", "ending", "ok", "valid", "paused", "asked"))
    with tempfile.TemporaryDirectory() as td, open(os.devnull, "w") as quiet, \
            contextlib.redirect_stdout(quiet), contextlib.redirect_stderr(quiet), \
            mock.patch.object(sys, "argv", ["bridge_task.py", "--task", "calc", *agent, "--runs", "0", "--out", td]), \
            mock.patch.object(bridge_task, "Bridge", bridge), mock.patch.object(bridge_task.time, "sleep"), \
            mock.patch.object(bridge_task, "run_once", return_value=done):
        try:
            bridge_task.main()
        except SystemExit:
            return "refused"
        return json.loads((Path(td) / "runs.jsonl").read_text())["agent"]


checks["bridge_task: every agent run.py starts it with (default, default:anthropic, jiuwen) runs and is recorded"] = all(
    recorded_agent("--agent", agent) == agent for agent in ("default", "default:anthropic", "jiuwen"))
checks["bridge_task: without --agent nothing runs, so no result goes in without its agent"] = recorded_agent() == "refused"


def bridge_command(**kw):
    """The command line Bridge starts, with no process started."""
    with tempfile.TemporaryDirectory() as td, mock.patch.object(bridge_task.subprocess, "Popen") as popen:
        bridge_task.Bridge(Path(td), "l", **kw).close()
        return popen.call_args.args[0][1:]


def form_in(browser):
    """The browser the form opens in and the task's text, with --browser naming this program."""
    with mock.patch.object(bridge_task, "CHROME", bridge_task.CHROME), \
            mock.patch.dict(bridge_task.TASKS, bridge_task.TASKS):
        bridge_task.use_browser(browser)
        return bridge_task.CHROME, bridge_task.TASKS["form"]


checks["bridge_task: --private-app keeps the agent to that app; without it the bridge starts as before"] = (
    bridge_command(private_app="Calculator") == ["-m", "openskydive_bridge", "--private-app", "Calculator"]
    and bridge_command() == ["-m", "openskydive_bridge"])
_browser = "/x/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"


def started_with(*options):
    """The app main() limits the bridge to and the browser it opens, for these options (no bridge starts)."""
    with mock.patch.object(bridge_task, "Bridge") as bridge, mock.patch.object(bridge_task, "use_browser") as browser:
        recorded_agent("--agent", "jiuwen", *options, bridge=bridge)
        return bridge.call_args.args[-1], [call.args[0] for call in browser.call_args_list]


checks["bridge_task: main() passes --private-app and --browser on, and neither when not given"] = (
    started_with("--private-app", "Calculator", "--browser", _browser) == ("Calculator", [_browser])
    and started_with() == (None, []))
checks["bridge_task: --browser opens the form in that browser and names it in the task"] = (
    form_in(_browser)[0] == _browser and "in the Google Chrome for Testing window" in form_in(_browser)[1])
with tempfile.TemporaryDirectory() as td:
    (Path(td) / "tasks").mkdir(); (Path(td) / "tasks" / "runs.jsonl").write_text("{}\n")
    checks["run: an --out that holds an earlier run's results is refused before anything runs"] = (
        refused_before_preflight("--out", td))

import summarize  # noqa: E402
_click = lambda run, ok: {"run": run, "cold": run == 0, "ok": ok, "valid": True, "label": f"r{run}", "seed": run,
                          "clicks_per_min": 147, "reaction_mean_ms": 397.0, "accuracy_pct": 98.7, "stop": None}
try:
    click_cfg = summarize.click_config([_click(0, False), _click(1, True), _click(2, True), _click(3, True)], "e")
except AttributeError:
    click_cfg = None
checks["verdict: a click benchmark whose cold run failed is not a PASS (summarize's keys are the ones the verdict reads)"] = (
    click_cfg is not None and overall(summ(click_cfg), base, 3) == "FAIL")

from linux_ring_check import verdict as ring_verdict  # noqa: E402
_strip = lambda w, h, rects=0, top=0, under=False: dict(title="Vayun ring", viewable=True, width=w, height=h,
                                                         rects=rects, top_rects=top, pointer_in=under)
_ring = [_strip(1920, 6), _strip(1920, 6), _strip(6, 1068), _strip(6, 1068)]
checks["linux_ring_check: four thin strips with empty input shapes that the pointer goes through pass"] = all(
    ok for ok, _ in ring_verdict(_ring))
checks["linux_ring_check: tao's 1 px input shape, a framed strip whose frame takes clicks, a thick strip, a strip "
       "the pointer lands in, an unreadable shape or a missing strip fail"] = all(
    not all(ok for ok, _ in ring_verdict(r)) for r in (
        [_strip(1920, 6, rects=1)] + _ring[1:], [_strip(1920, 6, top=1)] + _ring[1:], [_strip(1920, 600)] + _ring[1:],
        [_strip(1920, 6, under=True)] + _ring[1:], [_strip(1920, 6, rects=None)] + _ring[1:], _ring[1:]))
_bar = lambda h: dict(title="Vayun", viewable=True, width=640, height=h, rects=None, top_rects=None,
                     pointer_in=None)
checks["linux_ring_check: a bar the pill's height (48 px, 96 at 2x) passes; one GTK kept 200 px tall fails"] = (
    all(ok for ok, _ in ring_verdict(_ring + [_bar(48)])) and all(ok for ok, _ in ring_verdict(_ring + [_bar(96)]))
    and not all(ok for ok, _ in ring_verdict(_ring + [_bar(200)])))

for k, v in checks.items():
    print(("PASS " if v else "FAIL ") + k)
for k, why in skips.items():
    print(f"SKIP {k} ({why})")
sys.exit(0 if all(checks.values()) else 1)
