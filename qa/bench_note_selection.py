"""Run the reference selector once per sample in a single offline process."""

import importlib.util
import json
import statistics
import sys
from pathlib import Path
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]


def main():
    spec = importlib.util.spec_from_file_location(
        "reference_notes", ROOT / "bridge/openskydive_bridge/app_notes.py"
    )
    reference = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(reference)
    if sys.argv[1:] not in ([], ["--unicode"]):
        raise SystemExit("Usage: bench_note_selection.py [--unicode]")
    fixture = "notes-unicode-cases.json" if sys.argv[1:] else "notes-cases.json"
    cases = json.loads((ROOT / "qa/windows-runtime" / fixture).read_text(encoding="utf-8"))
    notes = cases["notes"]
    expected = [{name: notes[name] for name in keys} for keys in cases["expected"]]
    elapsed = []
    for _ in range(31):
        start = perf_counter_ns()
        result = [reference.notes_for(notes, text, "") for text in cases["requests"]]
        elapsed.append(perf_counter_ns() - start)
        if result != expected:
            raise ValueError("Incorrect app selection")
    print(json.dumps({
        "selector": "python",
        "batch": len(result),
        "first_ns": elapsed[0],
        "warm_ns": elapsed[1:],
        "median_ns": statistics.median(elapsed[1:]),
        "p95_ns": sorted(elapsed[1:])[28],
    }))


if __name__ == "__main__":
    main()
