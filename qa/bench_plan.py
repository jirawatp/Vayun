"""Compare single-step and batched run_plan calls against a synthetic four-key display.

The desktop is a state machine. It never executes code or connects to a driver or model.
Time includes planning checks and simulated answers, excluding model and human latency.
"""

import asyncio
import json
import platform
import sys
from pathlib import Path
from statistics import median
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from openskydive_bridge.gate import Decision, Gate
from openskydive_bridge.plan_runner import PlanRun, Reply
from openskydive_bridge.scope import EveryApp


class Display:
    def __init__(self, scenario):
        self.scenario = scenario
        self.keys = ["1", "โอนเงิน" if scenario == "thai" else "2", "3", "4"]
        self.value = ""
        self.reads = 0
        self.questions = []
        self.gate = Gate("act", EveryApp(), confirm_all=True)

    async def read(self, code):
        self.reads += 1
        if code.startswith("print(computer.list_windows("):
            return Reply(True, "app=0 window=0 'Display'")
        assert code == 'computer.app("Display").read(view="tree", full=True)'
        buttons = "".join(f"{i} button {name}\n" for i, name in enumerate(self.keys, 1))
        return Reply(True, f'Window 0, App: "Display"\nTree: full\n{buttons}5 text {self.value or "0"}')

    async def act(self, title, code, *, risky=False, ready=None):
        key = len(self.questions) + 1
        assert code == f'computer.app("Display").element({key}).click()'
        assert self.gate.check(title, code, risky=risky) is Decision.CONFIRM
        self.questions.append(risky)
        if risky or (self.scenario == "skip" and key == 2):
            return "Not run: the user chose Skip."
        if not (self.scenario == "stuck" and key == 2):
            self.value += str(key)
        return Reply(True, "ok")


async def run(batch, scenario="success"):
    desktop = Display(scenario)
    steps = [{"kind": "click", "element": i, "title": "Next", "label": name,
              "expect": {"kind": "tree_text", "text": "text " + "1234"[:i]}}
             for i, name in enumerate(desktop.keys, 1)]
    calls = payload = 0
    for start in range(0, len(steps), batch):
        args = {"app": "Display", "steps": steps[start:start + batch]}
        if start + batch >= len(steps):
            args.update(done=True, summary="Display shows 1234.")
        # Make the duration fields in the synthetic reply stable for the byte count.
        # The outer timer measures the real elapsed time. Each check gets one read.
        outcome = await PlanRun(desktop, clock=lambda: 0.0, timeouts={"tree_text": 0})(args)
        calls += 1
        payload += len(json.dumps(args, ensure_ascii=False, separators=(",", ":")).encode())
        payload += len(outcome.text.encode())
        if not outcome.complete:
            break
    if scenario == "success":
        assert outcome.finished and desktop.value == "1234"
        assert desktop.questions == [False] * 4
    else:
        assert not outcome.complete and not outcome.finished and desktop.value == "1"
        assert desktop.questions == [False, scenario == "thai"]
        assert outcome.records[-1]["result"] == ("check failed" if scenario == "stuck" else "refused")
    return calls, desktop.reads, len(desktop.questions), payload


async def main():
    print(f"Python {platform.python_version()}, {platform.machine()}, synthetic display")
    batches = (1, 4)
    for batch in batches:
        for scenario in ("skip", "stuck", "thai"):
            await run(batch, scenario)
    print("Both stop on Skip, a failed check or a refused Thai transfer. No later step is sent.")
    results = {batch: await run(batch) for batch in batches}
    samples = {batch: [] for batch in batches}
    for i in range(7):
        for batch in (batches if i % 2 == 0 else batches[::-1]):
            start = perf_counter()
            for _ in range(30):
                await run(batch)
            samples[batch].append((perf_counter() - start) * 1000 / 30)
    print("Batch  tool calls  reads  questions  arg + reply bytes  median ms")
    for batch in batches:
        calls, reads, questions, payload = results[batch]
        print(f"{batch:5} {calls:11} {reads:6} {questions:10} {payload:18} {median(samples[batch]):10.3f}")


if __name__ == "__main__":
    asyncio.run(main())
