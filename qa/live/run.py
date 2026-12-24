#!/usr/bin/env python3
"""Live QA suite for Vayun: click benchmark, Calculator task, form page task.

  python3 qa/live/run.py                         # preflight, then every task, then the summary
  python3 qa/live/run.py --preflight-only        # only check the preconditions
  python3 qa/live/run.py --tasks calc --agents default,jiuwen --warm 3 --model claude-sonnet-5-5

Uses the real screen, mouse and keyboard. See qa/live/README.md for preconditions and outputs.
Standard library only; it drives the repository's bridge venv (bridge/.venv) as a subprocess.
"""
import argparse, json, os, signal, socket, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
CHROME = Path("/Applications/Google Chrome.app")
MODEL_CACHE = Path.home() / ".cache/huggingface/hub/models--microsoft--GUI-Actor-2B-Qwen2-VL"
NO_AX = "accessibility permission unavailable"
# The fast agent and the click benchmark live in agent/ (PR #6). On a checkout without it they are skipped,
# with this reason, and only the default agent's calc and form tasks run.
FAST = (REPO / "agent" / "vayun").is_dir()
NO_FAST = "this checkout has no agent/ (the fast agent and the click benchmark are not part of it)"
# The bridge has no fast agent (it stops on VAYUN_AGENT=fast): calc and form run only on its own agents.
NO_FAST_TASKS = "calc and form run on the bridge's agents (default, default:anthropic, jiuwen), not on the fast agent"

PROBE = r"""
import json, os, subprocess
from computer_use import Computer
out = {}
with Computer() as c:
    t = c.app("Finder").read(view="tree").text
    out["ax_ok"] = %r not in t
    v = c.app("Finder").read(view="both", visual="always").text
    out["screen_ok"] = "screen recording permission denied" not in v
    ps = subprocess.run(["ps", "-axo", "command"], capture_output=True, text=True).stdout
    out["driver"] = sorted({l.split(".app/")[0] + ".app" for l in ps.splitlines() if l.startswith("/") and "python" not in l and "Jiuwen CUA.app/Contents/" in l})
try:
    import vayun as source  # the fast agent, where agent/ is installed
except ImportError:
    import openskydive_bridge as source
out["source_file"] = source.__file__
print("PROBE " + json.dumps(out))
""" % NO_AX


def git(*args, cwd=REPO):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True).stdout.strip()


def binding(path):
    """Commit and dirtiness of the git tree that contains path."""
    d = Path(path).parent
    return {"tree": git("rev-parse", "--show-toplevel", cwd=d), "commit": git("rev-parse", "HEAD", cwd=d),
            "dirty": bool(git("status", "--porcelain", "--untracked-files=no", "--", "agent", "bridge",
                              cwd=git("rev-parse", "--show-toplevel", cwd=d)))}  # product code only, not qa/live


def driver_env(extra=None):
    env = os.environ.copy()
    env.update({"BENCH_GRANTED_DRIVER": "0", "COMPUTER_USE_POINTER": "0"})  # the driver as installed, no borrowed copy
    env.update(extra or {})
    return env


def probe(python):
    r = subprocess.run([python, "-c", PROBE], capture_output=True, text=True, env=driver_env(), timeout=120)
    for line in r.stdout.splitlines():
        if line.startswith("PROBE "):
            return json.loads(line[6:])
    return {"error": (r.stderr or r.stdout)[-500:]}


def preflight(a, need_cloud, need_click, need_fast=False):
    rep, problems = {"repo": binding(REPO / "README.md")}, []
    if need_cloud:
        rep["anthropic_api_key"] = bool(os.environ.get("ANTHROPIC_API_KEY"))  # presence only, never the value
        if not rep["anthropic_api_key"]:
            problems.append("ANTHROPIC_API_KEY is not set in the environment (needed for the calc and form tasks)")
    for name, py, needed in (("bridge", a.bridge_python, need_cloud), ("agent", a.agent_python, need_click)):
        if not needed:
            continue
        if not Path(py).exists():
            problems.append(f"{name} python not found: {py}")
            continue
        p = probe(py)
        rep[f"{name}_probe"] = p
        if "error" in p:
            problems.append(f"{name}: driver probe failed: {p['error']}")
            continue
        # The default agent runs its driver in an MCP child that gets only a minimal environment; it must
        # resolve the same driver as this probe (a venv hook that ignores BENCH_GRANTED_DRIVER would not).
        q = "import computer_use.paths as p; print(p.repository_root())"
        roots = {n: subprocess.run([py, "-c", q], capture_output=True, text=True, env=e).stdout.strip()
                 for n, e in (("full_env", driver_env()), ("minimal_env", {"HOME": str(Path.home()), "PATH": "/usr/bin:/bin"}))}
        p["driver_root"] = roots
        if len(set(roots.values())) != 1:
            problems.append(f"{name}: a child process with a minimal environment resolves another driver ({roots}); "
                            "use a venv without a driver-redirect .pth")
        src = binding(p["source_file"])
        rep[f"{name}_source"] = src
        same = src["commit"] == rep["repo"]["commit"] or subprocess.run(
            ["git", "diff", "--quiet", src["commit"], rep["repo"]["commit"], "--", "agent", "bridge"], cwd=REPO).returncode == 0
        src["same_product_code"] = same  # the suite's own commits only touch qa/live
        if not same or src["dirty"]:
            problems.append(f"{name} venv imports {src['tree']} at {src['commit'][:7]} (dirty={src['dirty']}), "
                            f"not this repo at {rep['repo']['commit'][:7]}")
        if not p["ax_ok"]:
            problems.append(f"{name}: the desktop driver has no Accessibility permission; grant it in System Settings > "
                            f"Privacy & Security > Accessibility to: {', '.join(p['driver']) or 'the Jiuwen CUA.app under ~/.computer-use/runtime/'}")
        if not p.get("screen_ok"):
            problems.append(f"{name}: the desktop driver has no Screen Recording permission (the default agent then works "
                            f"blind from the tree); grant Screen Recording to: {', '.join(p['driver'])}")
    if need_fast or need_click:
        for app, perm in (("SkydiveCapture.app", "Screen Recording"), ("SkydiveInput.app", "Input Monitoring")):
            path = REPO / "agent/native/dist" / app
            if not path.exists():
                problems.append(f"{path} is not built (cd agent && native/build.sh); the fast agent needs it")
            else:
                rep.setdefault("helpers", {})[app] = f"{path} (needs {perm}; not checkable here, a missing grant fails the fast agent's runs)"
    if not CHROME.exists():
        problems.append(f"Google Chrome not found at {CHROME}")
    if need_click and not MODEL_CACHE.exists():
        problems.append("GUI-Actor-2B model not downloaded (cd agent && uv run hf download microsoft/GUI-Actor-2B-Qwen2-VL)")
    rep["problems"] = problems
    return rep


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


def agent_env(agent, model, port):
    key = os.environ["ANTHROPIC_API_KEY"]
    env = driver_env({"VAYUN_MODEL": model})
    for k in ("VAYUN_AGENT", "VAYUN_API_BASE", "VAYUN_API_KEY", "ANTHROPIC_BASE_URL", "OPENROUTER_API_KEY",
              "QA_ANTHROPIC_BASE"):
        env.pop(k, None)
    # "default" is the agent the baseline was recorded with: computer-use's own, the classic agent since the jiuwen
    # agent became the bridge's default. "jiuwen" is that default.
    if agent == "default:anthropic":  # the classic agent with provider anthropic (its Anthropic client, prompt caching)
        env.update(VAYUN_AGENT="classic", VAYUN_PROVIDER="anthropic", ANTHROPIC_API_KEY=key,
                   QA_ANTHROPIC_BASE=f"http://127.0.0.1:{port}")
    elif agent in ("default", "jiuwen"):  # OpenAI-compatible endpoint, through the recording proxy
        env.update(VAYUN_AGENT="classic" if agent == "default" else "jiuwen", VAYUN_PROVIDER="custom",
                   VAYUN_API_BASE=f"http://127.0.0.1:{port}/v1/", VAYUN_API_KEY=key)
    else:
        # The PR #6 fast agent lives in agent/, not in this bridge, which stops on VAYUN_AGENT=fast.
        raise SystemExit(f"agent {agent!r}: {NO_FAST_TASKS}")
    return env


def run_click(a, out):
    """The click benchmark's runs; the first non-zero exit code among them, or 0."""
    d = out / "click"; d.mkdir(parents=True, exist_ok=True)
    failed = 0
    seeds = [1] + [1 + i % 3 for i in range(a.warm)]  # run 0 (cold, seed 1), then seeds 1, 2, 3, ...
    for i, seed in enumerate(seeds):
        label = f"qa-click-r{i}-s{seed}"
        print(f"### click run {i} seed {seed} {time.strftime('%FT%TZ', time.gmtime())}", flush=True)
        cmd = [str(Path(a.agent_python).parent / "vayun"), "run", "click", "--engine", a.engine, "--grid", "16",
               "--duration", str(a.click_duration), "--seed", str(seed), "--label", label, "--out", str(d)]
        with open(d / f"{label}.log", "w") as log:
            rc = subprocess.run(cmd, cwd=REPO / "agent", env=driver_env(), stdout=log, stderr=subprocess.STDOUT).returncode
        failed = failed or rc
        time.sleep(3)
    return failed


def run_cloud(a, out, task, agent, port):
    """One config's cold and warm runs through bridge_task.py; its exit code (not 0 only if it crashed)."""
    print(f"### {agent} {task} {a.model} {time.strftime('%FT%TZ', time.gmtime())}", flush=True)
    return subprocess.run([a.bridge_python, str(HERE / "bridge_task.py"), "--task", task, "--agent", agent,
                    "--runs", str(a.warm), "--out", str(out / "tasks"), "--confirm", a.confirm,
                    *(["--diag"] if a.diag else [])],
                   cwd=REPO / "bridge", env=agent_env(agent, a.model, port)).returncode


def at_least_one(text):
    n = int(text)
    if n < 1:
        raise argparse.ArgumentTypeError("needs at least 1: the verdict compares warm runs, and with none there is nothing to compare")
    return n


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tasks", default="click,calc,form" if FAST else "calc,form")
    ap.add_argument("--agents", default="default",
                    help="for calc and form: default (the classic agent, provider custom, OpenAI-compatible), "
                         "default:anthropic (the classic agent with provider anthropic, its Anthropic client with prompt "
                         "caching), jiuwen (the bridge's default agent, provider custom)")
    ap.add_argument("--model", default="claude-sonnet-5-5", help="the same cloud model for both agents")
    ap.add_argument("--warm", type=at_least_one, default=3, help="warm runs after the one cold run, per config (at least 1)")
    ap.add_argument("--engine", default="gui-actor-mlx", help="local click engine for the click benchmark")
    ap.add_argument("--click-duration", type=int, default=60)
    ap.add_argument("--bridge-python", default=str(REPO / "bridge/.venv/bin/python"))
    ap.add_argument("--agent-python", help="python for the click benchmark (default: the bridge python, so one "
                    "driver serves all tasks: macOS keeps one Accessibility entry per driver bundle id)")
    ap.add_argument("--out", default=str(REPO / "qa/live/results" / time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())))
    ap.add_argument("--preflight-only", action="store_true")
    ap.add_argument("--write-baseline", action="store_true",
                    help="store this run's numbers as the baseline for its configs (only on a clean agent/ and bridge/)")
    smoke_args = ap.add_mutually_exclusive_group()  # both at once would skip the check and then run everything
    smoke_args.add_argument("--smoke-only", action="store_true", help="preflight and smoke check, then stop")
    smoke_args.add_argument("--no-smoke", action="store_true", help="skip the smoke check (it clicks Calculator's AC once)")
    ap.add_argument("--confirm", choices=["allow", "skip", "off"], default="allow",
                    help="calc/form: how the suite answers the bridge's questions (see bridge_task.py)")
    ap.add_argument("--diag", action="store_true", help="calc/form: log the pause check's decisions and every input "
                    "event (agent/native/dist/SkydiveInput.app) next to each run; product code is unchanged")
    a = ap.parse_args()
    tasks = a.tasks.split(","); agents = a.agents.split(",")
    unknown = [t for t in tasks if t not in ("click", "calc", "form")] + [x for x in agents if x not in ("default", "default:anthropic", "jiuwen", "fast")]
    if unknown:
        ap.error(f"unknown task or agent: {', '.join(unknown)} (tasks: click, calc, form; agents: default, default:anthropic, jiuwen, fast)")
    if "fast" in agents and any(t in ("calc", "form") for t in tasks):
        ap.error(f"agent fast: {NO_FAST_TASKS}; give it only the click task")
    out = Path(a.out)
    if (out / "meta.json").exists() or (out / "tasks" / "runs.jsonl").exists() or any(out.glob("click/*")):
        ap.error(f"{out} already holds a run's results, which would be counted with this one; name a new --out")
    skipped = []
    if not FAST:
        skipped = [f"task {t}" for t in tasks if t == "click"] + [f"agent {x}" for x in agents if x == "fast"]
        tasks = [t for t in tasks if t != "click"]; agents = [x for x in agents if x != "fast"]
        for s in skipped:
            print(f"SKIP {s}: {NO_FAST}", flush=True)
        if not tasks or not agents:
            print("nothing left to run", file=sys.stderr)
            return 2
    a.agent_python = a.agent_python or a.bridge_python
    cloud_tasks = [t for t in tasks if t in ("calc", "form")]

    pf = preflight(a, bool(cloud_tasks), "click" in tasks, bool(cloud_tasks) and "fast" in agents)
    pf["skipped"] = [f"{s}: {NO_FAST}" for s in skipped]
    print(json.dumps(pf, indent=1), flush=True)
    n_cloud = len(cloud_tasks) * len(agents) * (a.warm + 1)
    est_min = ("click" in tasks) * (a.warm + 1) * (a.click_duration + 40) / 60 + n_cloud * 35 / 60
    print(f"estimated screen time: about {est_min:.0f} min; do not touch the mouse or keyboard meanwhile", flush=True)
    if pf["problems"]:
        print("PREFLIGHT FAILED:\n- " + "\n- ".join(pf["problems"]), file=sys.stderr)
        return 2
    if a.preflight_only:
        return 0
    if not a.no_smoke:  # each agent's own path, ~20 s, no cloud; stops before the long run
        smoke_agents = list(dict.fromkeys((agents if cloud_tasks else []) + (["fast"] if "click" in tasks else [])))
        r = subprocess.run([a.bridge_python, str(HERE / "smoke.py"), "--agents", ",".join(smoke_agents), "--json"],
                           cwd=REPO / "bridge", env=driver_env(), capture_output=True, text=True)
        line = (r.stdout.strip().splitlines() or ["{}"])[-1]
        try:
            smoke = json.loads(line)
        except ValueError:
            smoke = {"ok": False, "results": [], "error": (r.stderr or r.stdout)[-500:]}
        pf["smoke"] = smoke
        for x in smoke.get("results", []):
            print(f"smoke {'PASS' if x['ok'] else 'FAIL'} {x['check']}: {x['detail']}" + (f"  -> {x['fix']}" if x.get("fix") else ""), flush=True)
        for n in smoke.get("notes", []):
            print(f"smoke NOTE {n}", flush=True)
        if not smoke.get("ok"):
            print("SMOKE FAILED" + (f": {smoke['error']}" if smoke.get("error") else ""), file=sys.stderr)
            return 2
        if a.smoke_only:
            return 0

    out = Path(a.out).resolve(); out.mkdir(parents=True, exist_ok=True)  # click runs use cwd agent/
    planned = (["click/fast"] if "click" in tasks else []) + [f"{t}/{x}" for t in cloud_tasks for x in agents]
    meta = {"started": time.time(), "argv": sys.argv, "model": a.model, "warm": a.warm, "engine": a.engine, "confirm": a.confirm,
            "planned": planned, "exits": {},
            "tasks": tasks, "agents": agents, "preflight": pf}
    (out / "meta.json").write_text(json.dumps(meta, indent=1))
    proxy = None
    try:
        if "click" in tasks:
            meta["exits"]["click/fast"] = run_click(a, out)
        if cloud_tasks:
            port = free_port()
            proxy = subprocess.Popen([sys.executable, str(HERE / "rec_proxy.py"), str(port), str(out / "proxy.jsonl")])
            time.sleep(1.0)
            for task in cloud_tasks:
                for agent in agents:
                    meta["exits"][f"{task}/{agent}"] = run_cloud(a, out, task, agent, port)
    finally:
        if proxy:
            proxy.send_signal(signal.SIGTERM); proxy.wait()
    meta["ended"] = time.time()
    (out / "meta.json").write_text(json.dumps(meta, indent=1))
    rc = subprocess.run([sys.executable, str(HERE / "summarize.py"), str(out)]
                        + (["--write-baseline"] if a.write_baseline else [])).returncode
    print(f"results: {out}")
    return rc


if __name__ == "__main__":
    sys.exit(main())
