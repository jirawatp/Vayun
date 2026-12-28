"""Check one staged Windows runtime before or after removing the Milvus stack.

One cold and five warm samples each walk the packaged runtime and assemble
both agents. No turns, model requests or real driver connections. The import
trap also detects attempts swallowed by optional dependency handling.
"""

import importlib
import json
import os
from pathlib import Path
import sys
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from qa.bench_runtime_probe import (
    BUILD, PYTHON, STAGED, WARM, environment, exercise, offline, require, worker_job,
)

SITE = PYTHON.parent / "Lib/site-packages"
PACKAGES = {"pymilvus": "pymilvus", "pandas": "pandas", "grpc": "grpcio"}


class BlockMilvus:
    def __init__(self):
        self.attempts = set()

    def find_spec(self, fullname, path=None, target=None):
        root = fullname.partition(".")[0]
        if root in PACKAGES:
            self.attempts.add(root)
            raise ModuleNotFoundError("Excluded dependency", name=fullname)

    def check(self):
        require(not self.attempts and not any(name.partition(".")[0] in PACKAGES for name in sys.modules),
                "Milvus stack imported")


class NoDriver:
    """No start, activity_turn, call, session, or subprocess."""

    def __init__(self, *args, **kwargs):
        pass


def worker_env(home):
    env = environment(home, "full")
    env.update(VAYUN_PROVIDER="ollama", VAYUN_MODEL="offline-check", VAYUN_RUN_LOG="off",
               COMPUTER_USE_PRESTART_WORKER="0")
    return env


def check_package(variant):
    require(variant in ("before", "after") and SITE.is_dir() and PYTHON.is_file()
            and not PYTHON.is_symlink(), "Missing staged runtime")
    before = variant == "before"
    for module, dist in PACKAGES.items():
        metadata = list(SITE.glob(dist + "-*.dist-info"))
        directory = SITE / module
        require((directory / "__init__.py").is_file() and len(metadata) == 1 if before
                else not directory.exists() and not metadata and not (SITE / (module + ".py")).exists(),
                "Wrong staged package")
    require((SITE / "pandas.libs").exists() == before, "Wrong staged native libraries")


def assemble(name):
    from computer_use_agent import toolkit
    from openskydive_bridge import agent_choice, foreground
    from openskydive_bridge.jiuwen_agent import JiuwenAgent
    from openskydive_bridge.real_agent import RealAgent

    # Only construct the toolkits and rails. Never call warm(), which connects
    # the driver, or ask for the foreground window or an idle-input monitor.
    toolkit.McpConnection = NoDriver
    toolkit.build_idle_probe = denied
    foreground.front_reader = lambda: None
    env = dict(os.environ, VAYUN_AGENT=name)
    jiuwen = agent_choice.chosen(env)
    require(jiuwen == (name == "jiuwen"), "Unexpected agent choice")
    agent = (JiuwenAgent if jiuwen else RealAgent)(env)
    result = agent._build()
    require(agent._toolkit is result.toolkit and type(result.toolkit.connection) is NoDriver
            and agent._offers_plan is jiuwen, "Incomplete agent assembly")


def denied(*args, **kwargs):
    raise PermissionError("No input devices")


def worker(variant):
    require(sys.platform == "win32" and Path(sys.executable) == PYTHON and sys.flags.isolated
            and sys.flags.dont_write_bytecode and Path.cwd().parent == BUILD
            and dict(os.environ) == worker_env(Path.cwd()), "Use harness")
    trap = BlockMilvus()
    sys.meta_path.insert(0, trap)
    sys.path.insert(0, str(STAGED))
    sys.addaudithook(offline)
    stage = "setup"
    with os.fdopen(os.dup(1), "w", encoding="ascii") as wire, open(os.devnull, "w") as sink:
        os.dup2(sink.fileno(), 1)
        os.dup2(sink.fileno(), 2)
        try:
            trap.check()
            print("READY", file=wire, flush=True)
            for phase, count in (("cold", 1), ("warm", WARM)):
                require(sys.stdin.readline(16) == phase + "\n", "Bad phase")
                times = []
                for _ in range(count):
                    start = perf_counter_ns()
                    stage = "runtime_problem"
                    from openskydive_bridge import runtime_probe
                    require(Path(runtime_probe.__file__) == STAGED / "openskydive_bridge/runtime_probe.py",
                            "Wrong probe")
                    require(runtime_probe.runtime_problem(importlib.import_module) is None, "Runtime failed")
                    trap.check()
                    for stage in ("jiuwen", "classic"):
                        assemble(stage)
                        trap.check()
                    times.append(perf_counter_ns() - start)
                print(json.dumps(times), file=wire, flush=True)
            require(sys.stdin.readline(16) == "quit\n", "Bad shutdown")
            trap.check()
        except Exception as exc:
            # Never relay SDK output, exception messages, or the environment.
            with Path("failure.json").open("x", encoding="ascii") as file:
                json.dump(dict(stage=stage, error=type(exc).__name__, attempts=sorted(trap.attempts)), file)
            raise


async def trial(variant):
    import asyncio
    import subprocess
    import tempfile
    from qa.bench_mcp_handoff import sample

    check_package(variant)
    BUILD.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=BUILD) as tmp:
        home = Path(tmp)
        env = worker_env(home)
        read_job = worker_job()
        launched = perf_counter_ns()
        process = await asyncio.create_subprocess_exec(
            str(PYTHON), "-I", "-B", str(Path(__file__).resolve()), "--worker", variant,
            cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW, limit=2048)
        try:
            async with asyncio.timeout(180):
                report = await exercise(process, launched, sample, read_job)
            return dict(variant=variant, blocked_imports=sorted(PACKAGES), attempts=[],
                        workload=["runtime_problem", "jiuwen_build", "classic_build"], **report)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
            failure = home / "failure.json"
            if failure.is_file():
                print(failure.read_text("ascii"), file=sys.stderr)


def main():
    import argparse
    import asyncio

    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    group = parser.add_mutually_exclusive_group(required=True)
    for variant in ("before", "after"):
        group.add_argument("--" + variant, action="store_const", dest="variant", const=variant)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    require(sys.platform == "win32", "Windows only")
    if args.out:
        require(args.out.parent.is_dir() and args.out.suffix.lower() == ".json" and not args.out.exists(),
                "Choose a new JSON path")
    report = json.dumps(asyncio.run(trial(args.variant)), indent=2)
    if args.out:
        with args.out.open("x", encoding="utf-8") as file:
            file.write(report + "\n")
    print(report)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--worker":
        worker(sys.argv[2])
    else:
        main()
