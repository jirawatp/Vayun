"""Time the title/code or element-label policy on synthetic strings in one offline process."""

import json
import statistics
import sys
from pathlib import Path
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]


def main():
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT / "bridge"))
    from openskydive_bridge import gate

    if Path(gate.__file__).resolve() != ROOT / "bridge/openskydive_bridge/gate.py":
        raise RuntimeError("Expected the local gate")
    if sys.argv[1:] == ["--labels"]:
        classify, fixture = gate.risky_element, "commitment-labels.json"
    elif not sys.argv[1:]:
        classify, fixture = gate.risky_words, "commitment-cases.json"
    else:
        raise SystemExit("Usage: bench_commitment.py [--labels]")
    cases = json.loads((ROOT / "qa/windows-runtime" / fixture).read_text(encoding="utf-8"))
    if not cases or not all(isinstance(text, str) and isinstance(expected, bool) for text, expected in cases):
        raise ValueError("Expected text and boolean pairs")
    elapsed = []
    for _ in range(31):
        start = perf_counter_ns()
        results = [classify(text) for text, _ in cases]
        elapsed.append(perf_counter_ns() - start)
        for index, (result, (_, expected)) in enumerate(zip(results, cases, strict=True)):
            if result is not expected:
                raise ValueError(f"Incorrect result at case index {index}")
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
