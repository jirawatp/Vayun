"""Compare Drive input handling on synthetic tasks using a checkout's scripted test desktop.

Use the bridge Python. Pass a separate checkout's bridge directory to measure the old version.
The fixture records code strings without executing them. No network, model, input or screenshot.
"""

import argparse
import asyncio
from pathlib import Path
from statistics import median
import sys
from time import perf_counter_ns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bridge", type=Path, default=Path(__file__).resolve().parents[1] / "bridge")
    parser.add_argument("--rounds", type=int, default=50)
    args = parser.parse_args()
    if not (args.bridge / "tests/test_driving.py").is_file() or args.rounds <= 0:
        parser.error("Choose a bridge checkout with tests and a positive round count.")
    sys.path.insert(0, str(args.bridge.resolve()))
    from tests.test_driving import Driven

    read = ("Read notes", "computer.app('Notes').read()")
    move = ("Move in drag", "g.move_to((65, 40))")
    click = ("Select note", "computer.app('Notes').element(4).click()")
    edit = ("Write draft", "computer.app('Notes').element(7).type_text('สวัสดี')")

    async def simulate():
        drive = Driven(confirm=False)
        await drive.begin()
        samples, outcomes = [], []
        try:
            async with asyncio.timeout(5):
                for n, action in enumerate((move, click, read, click, click, read, edit, edit), 1):
                    start = perf_counter_ns()
                    await drive.step(action, n)
                    while not drive.answer(n):
                        await asyncio.sleep(0)
                    if n in (1, 4, 7):
                        samples.append((perf_counter_ns() - start) / 1_000_000)
                    outcomes.append(drive.answer(n).outcome)
            assert drive.desk.turns == 1
            assert all(outcomes[i] == "ran" for i in (0, 2, 3, 5, 6))
            return samples, tuple(outcomes[i] == "ran" for i in (1, 4, 7))
        finally:
            await drive.session.close()

    async def compare():
        await simulate()
        runs = [await simulate() for _ in range(args.rounds)]
        print("Drive tasks:", len(runs))
        for label, results in zip(("click after move without read", "duplicate click", "duplicate typing"),
                                  zip(*(flags for _, flags in runs))):
            print(label, "dispatched:", sum(results))
        times = [ms for samples, _ in runs for ms in samples]
        print(f"Median ms per intended action on the scripted desktop: {median(times):.3f}")

    asyncio.run(compare())


if __name__ == "__main__":
    main()
