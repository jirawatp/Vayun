"""Compare repeated accessibility reads with and without the second menu pass.

Run with bridge/.venv/bin/python qa/bench_element_labels.py. This uses only generated text.
Times exclude driver I/O, user confirmation and model work.
"""

import platform
import sys
from collections import OrderedDict
from pathlib import Path
from statistics import median
from timeit import Timer

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
from openskydive_bridge.element_labels import ElementLabels


class AlwaysScan(OrderedDict):
    """Force the full v0.3.0 menu pass even when the menu table is empty."""

    def __bool__(self):
        return True


def compare(count):
    text = ('Window 0: "Inbox"\nTree: full\n' +
            "".join(f"\t{i} row Bulletin {i}\n" for i in range(count)))
    before, after = ElementLabels(), ElementLabels()
    before._menu = AlwaysScan()
    timers = []
    for labels in (before, after):
        labels.saw(text)  # prime the existing label verdict cache for both
        timers.append(Timer(lambda labels=labels: labels.saw(text)))
    samples = [[], []]
    repeats = max(1, 5000 // count)
    for i in range(7):
        for index in (i % 2, 1 - i % 2):
            samples[index].append(timers[index].timeit(number=repeats) * 1000 / repeats)
    if vars(before) != vars(after):
        raise AssertionError("The resulting label tables differ")
    old, new = map(median, samples)
    print(f"{count:>8} {old:>12.3f} {new:>12.3f} {old / new:>8.2f}x")


if __name__ == "__main__":
    print(f"Python {platform.python_version()}, {platform.machine()}, median ms per warm read")
    print("Elements   always scan   current ms   speedup")
    for count in (100, 1000, 5000):
        compare(count)
