"""Measure only the notice detector on synthetic, already approved text."""

import json
import statistics
import sys
from pathlib import Path
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]


def main():
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT / "bridge"))
    from openskydive_bridge import drive_notice

    if Path(drive_notice.__file__).resolve() != ROOT / "bridge/openskydive_bridge/drive_notice.py":
        raise RuntimeError("Expected the checkout notice detector")
    cases = json.loads((ROOT / "qa/windows-runtime/drive-notice-cases.json").read_text(encoding="utf-8"))
    if len(cases) != 27:
        raise RuntimeError("Unexpected case count")
    inputs = [[{"type": "text", "text": text}] for text, _, _ in cases]
    expected = [drive_notice.Notice(kind, delay) if kind else None for _, kind, delay in cases]
    elapsed = []
    for _ in range(31):
        start = perf_counter_ns()
        results = [drive_notice.inspect_notice(content) for content in inputs]
        elapsed.append(perf_counter_ns() - start)
        for index, (actual, wanted) in enumerate(zip(results, expected, strict=True)):
            if actual != wanted:
                raise ValueError(f"Incorrect notice at case index {index}")
    print(json.dumps({
        "selector": "python",
        "batch": len(cases),
        "first_ns": elapsed[0],
        "warm_ns": elapsed[1:],
        "median_ns": statistics.median(elapsed[1:]),
        "p95_ns": sorted(elapsed[1:])[28],
    }))


if __name__ == "__main__":
    main()
